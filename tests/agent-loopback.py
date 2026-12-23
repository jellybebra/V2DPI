"""Run a debug macOS agent against a private helper socket, VLESS server and HTTPS origin."""
import argparse
import concurrent.futures
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import socket
import socketserver
import ssl
import subprocess
import tempfile
import threading
import time
import uuid

parser = argparse.ArgumentParser()
parser.add_argument("app", type=Path, help="staged debug V2DPI.app")
app = parser.parse_args().app.resolve() / "Contents"
agent = app / "MacOS/v2dpi-agent"
xray = app / "Resources/network/xray"


def start(server):
    threading.Thread(target=server.serve_forever, daemon=True).start()


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Site(http.server.BaseHTTPRequestHandler):
    urls = []

    def do_GET(self):
        Site.urls.append((self.headers["Host"], self.path))
        self.send_response(204)
        self.end_headers()

    def log_message(self, *_):
        pass


with tempfile.TemporaryDirectory(dir="/tmp", prefix="v2dpi-agent-") as work, contextlib.ExitStack() as stack:
    tmp = Path(work)
    cert, key = tmp / "cert.pem", tmp / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-nodes", "-newkey", "rsa:2048", "-days", "1",
                    "-subj", "/CN=example.com", "-addext", "subjectAltName=DNS:example.com",
                    "-keyout", key, "-out", cert], check=True, capture_output=True)
    site = stack.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site))
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    site.socket = tls.wrap_socket(site.socket, server_side=True)
    start(site)
    stack.callback(site.shutdown)
    vpn, vless, unavailable = port(), port(), port()
    uid = str(uuid.uuid4())
    config = {
        "log": {"loglevel":"error"},
        "inbounds": [
            {"tag": "client", "listen": "127.0.0.1", "port": vless, "protocol": "socks"},
            {"tag": "server", "listen": "127.0.0.1", "port": vpn, "protocol": "vless",
             "settings": {"decryption": "none", "clients": [{"id": uid}]}}],
        "outbounds": [
            {"tag": "vpn", "protocol": "vless", "settings": {
                "address": "127.0.0.1", "port": vpn, "id": uid, "encryption": "none"}},
            {"tag": "origin", "protocol": "freedom",
             "settings": {"redirect": f"127.0.0.1:{site.server_port}",
                          "finalRules": [{"action": "allow", "ip": ["127.0.0.1/32"]}]}}],
        "routing": {"rules": [
            {"type": "field", "inboundTag": ["client"], "outboundTag": "vpn"},
            {"type": "field", "inboundTag": ["server"], "outboundTag": "origin"}]}}
    xr = stack.enter_context(subprocess.Popen([xray, "run", "-c", "stdin:"], stdin=subprocess.PIPE,
                                               stdout=subprocess.DEVNULL, stderr=subprocess.PIPE))
    stack.callback(xr.terminate)
    xr.stdin.write(json.dumps(config).encode())
    xr.stdin.close()
    deadline = time.monotonic() + 5
    while True:
        if xr.poll() is not None:
            raise RuntimeError(xr.stderr.read().decode())
        try:
            with socket.create_connection(("127.0.0.1", vless), timeout=.2):
                break
        except OSError:
            if time.monotonic() > deadline:
                raise
            time.sleep(.05)

    catalog = json.loads(subprocess.check_output([app / "MacOS/v2dpi-update", "catalog-bundled"]))
    profile = next(p["document"] for p in catalog["profiles"] if p["id"] == "blocked")
    rule = {"domain": "example.com", "outbound": "dpi"}
    profile["routing"] = {"rules": [rule], "final": "direct", "default_domain_resolver": "direct-doh"}
    strategy = [profile["dpiArguments"], profile["lists"], False]
    signature = hashlib.sha256(json.dumps(strategy, separators=(",", ":"), sort_keys=True).encode()).hexdigest()
    info = {"vless": vless, "dpi": unavailable, "dns": unavailable, "interface": "lo0",
            "fast_retry": profile["fastRetry"], "dpi_policy": signature}

    # Exercise the shipped CLI framing, batch comparison and repeat accounting.
    # The privileged packet-engine path has a separate macOS integration test.
    token = os.urandom(32)
    trials = []
    class Trial(socketserver.StreamRequestHandler):
        def handle(self):
            assert self.rfile.read(32) == token
            size = int.from_bytes(self.rfile.read(4), "big")
            req = json.loads(self.rfile.read(size))
            trials.append(req)
            assert req["ip"] == "192.0.2.1" and req["url"] == "https://example.com/probe"
            opened = req["profile"] is not None or req["expect"] == "control-opens"
            self.wfile.write(json.dumps({"opened": opened, "http_status": 200 if opened else 403,
                                         "matched_sections": [1] if opened else [], "text_matched": opened}).encode())
    trial = stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 0), Trial))
    start(trial)
    stack.callback(trial.shutdown)
    info["trial"] = {"port": trial.server_address[1], "token": list(token)}

    class Status(socketserver.StreamRequestHandler):
        def handle(self):
            assert json.loads(self.rfile.readline()) == {"command": "status"}
            self.wfile.write(json.dumps({"running": True, "probe": info}).encode() + b"\n")

    sock = str(tmp / "status")
    helper = stack.enter_context(socketserver.ThreadingUnixStreamServer(sock, Status))
    start(helper)
    stack.callback(helper.shutdown)
    env = dict(os.environ, V2DPI_AGENT_TEST_SOCKET=sock, CURL_CA_BUNDLE=str(cert), SSL_CERT_FILE=str(cert))
    source, candidate = tmp / "original.json", tmp / "candidate.json"
    source.write_text(json.dumps(profile))

    def run(*args, ok=True):
        r = subprocess.run([agent, *args], env=env, capture_output=True, timeout=30)
        value = json.loads(r.stdout)
        assert (r.returncode == 0) == ok, (args, value, r.stderr)
        return value

    url = "https://example.com/probe"
    assert run("check", source)["valid"]
    assert run("trace", source, url)["route"] == "dpi"
    assert run("test", source, url, ok=False)["route"] == "dpi"
    assert Site.urls == []
    rule["outbound"] = "vless"
    candidate.write_text(json.dumps(profile))
    assert run("trace", candidate, url)["rule_index"] == 0
    assert Site.urls == []
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        results = list(pool.map(lambda _: run("test", candidate, url), range(2)))
    assert all(r["http_status"] == 204 and r["route"] == "vless" for r in results)
    assert Site.urls == [("example.com", "/probe")] * 2
    neighbor = run("trace", candidate, "https://other.example.com/")
    assert neighbor["route"] == "direct" and neighbor["rule_index"] is None
    profile["routing"]["rules"].insert(0, {"action": "sniff"})
    candidate.write_text(json.dumps(profile))
    pinned = run("test", candidate, url, "192.0.2.1")
    assert pinned["route"] == "vless" and pinned["http_status"] == 204 and pinned["rule_index"] == 1
    profile["routing"]["rules"].pop(0)
    profile["routing"]["final"] = "vless"
    candidate.write_text(json.dumps(profile))
    bad_cert = run("test", candidate, "https://other.example.com/probe", ok=False)
    assert bad_cert["route"] == "vless" and bad_cert["http_status"] is None
    rule.clear()
    rule.update({"ip_cidr": "192.0.2.1/32", "action": "reject"})
    candidate.write_text(json.dumps(profile))
    rejected = run("test", candidate, url, "192.0.2.1", ok=False)
    assert rejected["route"] == "reject" and rejected["rule_index"] == 0
    # Same URL, different rules for TCP and UDP. Use a fixed IP and sniff the
    # actual QUIC ClientHello, as a browser with a cached DNS answer would.
    profile["routing"]["rules"] = [
        {"action": "sniff"},
        {"domain": "example.com", "network": "udp", "action": "reject"},
        {"domain": "example.com", "network": "tcp", "outbound": "dpi"},
    ]
    candidate.write_text(json.dumps(profile))
    assert run("trace", candidate, url, "192.0.2.1")["route"] == "dpi"
    quic = run("trace", candidate, url, "192.0.2.1", "--http3")
    assert (quic["transport"], quic["route"], quic["rule_index"]) == ("udp", "reject", 1)
    denied = run("test", candidate, url, "192.0.2.1", "--http3", ok=False)
    assert denied["route"] == "reject" and denied["http_status"] is None
    report = run("zapret-test", url, source, "--repeat", "2", "--ip", "192.0.2.1", "--expect", "example")
    assert (report["transport"], report["strategy_source"]) == ("tcp", "profile_files")
    assert [r["successes"] for r in report["results"]] == [0, 2]
    assert [r["profile"] is None for r in trials] == [True, False, True, False]
    assert all(r["expect"] == "example" for r in trials)
    assert report["results"][1]["successes_with_failed_control"] == 2
    also_open = run("zapret-test", url, source, "--ip", "192.0.2.1", "--expect", "control-opens")
    assert [r["successes"] for r in also_open["results"]] == [1, 1]
    assert also_open["results"][1]["successes_with_failed_control"] == 0
    presets = run("zapret-test", url, "--ip", "192.0.2.1")["results"][1:]
    assert len(presets) >= 2 and all("--hostlist-domains=^example.com" in p["dpiArguments"] for p in presets)
    candidate.write_text("{}")
    assert "error" in run("check", candidate, ok=False)
    print("PASS: failed DPI, modified VLESS rule, verified TLS + HTTP 204, concurrent probes, fallback, IP reject and invalid profile")
