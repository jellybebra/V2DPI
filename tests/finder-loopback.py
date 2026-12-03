"""Exercise the packaged macOS Finder with a private REALITY server, HTTPS origin, DNS and Worker."""

import argparse
import contextlib
import http.server
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import socketserver
import ssl
import struct
import subprocess
import tempfile
import threading
import time
import uuid


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("app", type=Path)
    app = parser.parse_args().app.resolve()
    xray = app / "Contents/Resources/network/xray"
    helper = app / "Contents/MacOS/zapret-helper"
    with tempfile.TemporaryDirectory() as work, contextlib.ExitStack() as cleanup:
        tmp = Path(work)
        cert, key = tmp / "ca.pem", tmp / "key.pem"
        (tmp / "tls.cnf").write_text("""
[req]
distinguished_name = name
x509_extensions = ext
prompt = no
[name]
CN = example.com
[ext]
basicConstraints = critical,CA:TRUE
subjectAltName = IP:127.0.0.1,DNS:example.com,DNS:www.cloudflare.com,DNS:www.gstatic.com,DNS:worker.example.com,DNS:speed.cloudflare.com
""")
        subprocess.run(
            [
                "openssl",
                "req",
                "-x509",
                "-nodes",
                "-newkey",
                "rsa:2048",
                "-days",
                "1",
                "-config",
                tmp / "tls.cnf",
                "-keyout",
                key,
                "-out",
                cert,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        writes, requests = [], []
        write_token = secrets.token_urlsafe(32)

        class HTTPS(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def reply(self, status, body=b""):
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                requests.append(self.path)
                if self.path == "/enabled-feed":
                    self.reply(200, uri.encode())
                elif self.path == "/generate_204":
                    self.reply(204)
                elif self.path == "/cdn-cgi/trace":
                    self.reply(200, b"loc=DE\nip=192.0.2.41\n")
                elif self.path == "/__down?bytes=262144":
                    self.reply(200, bytes(262144))
                else:
                    self.reply(404)

            def do_POST(self):
                length = int(self.headers["Content-Length"])
                if self.path == "/__up" and length == 262144:
                    self.rfile.read(length)
                    self.reply(200)
                else:
                    self.reply(400)

            def do_PUT(self):
                if (
                    self.path != "/api/snapshot"
                    or self.headers.get("Authorization") != "Bearer " + write_token
                ):
                    self.reply(403)
                    return
                value = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                writes.append(value)
                self.reply(
                    200,
                    json.dumps(
                        {
                            "ok": True,
                            "count": len(value["configs"]),
                            "policy_version": 2,
                            "max_age": 300,
                        }
                    ).encode(),
                )

        class DNS(socketserver.BaseRequestHandler):
            def handle(self):
                packet, sock = self.request
                reply = (
                    packet[:2]
                    + struct.pack("!5H", 0x8180, 1, 1, 0, 0)
                    + packet[12:]
                    + bytes.fromhex("c00c000100010000003c0004c0000201")
                )
                sock.sendto(reply, self.client_address)

        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.set_alpn_protocols(["http/1.1"])
        tls.load_cert_chain(cert, key)

        class Origin(http.server.ThreadingHTTPServer):
            # REALITY may keep a decoy TLS handshake open. Accept other clients concurrently.
            def finish_request(self, request, address):
                request.settimeout(5)
                try:
                    with tls.wrap_socket(request, server_side=True) as secure:
                        super().finish_request(secure, address)
                except (ssl.SSLError, ConnectionError, TimeoutError):
                    pass

        https = Origin(("127.0.0.1", 0), HTTPS)
        dns = socketserver.ThreadingUDPServer(("127.0.0.1", 0), DNS)
        for service in (https, dns):
            threading.Thread(target=service.serve_forever, daemon=True).start()
            cleanup.callback(service.server_close)
            cleanup.callback(service.shutdown)
        pair = subprocess.check_output([xray, "x25519"], text=True)
        private, public = [line.split(": ", 1)[1] for line in pair.splitlines()[:2]]
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        uid = str(uuid.uuid4())
        target = "127.0.0.1:" + str(https.server_port)

        def local(tag, dest):
            return {
                "tag": tag,
                "protocol": "freedom",
                "settings": {
                    "redirect": dest,
                    "finalRules": [{"action": "allow", "ip": ["127.0.0.1/32"]}],
                },
            }

        cfg = {
            "log": {"loglevel": "info"},
            "inbounds": [
                {
                    "listen": "127.0.0.1",
                    "port": port,
                    "protocol": "vless",
                    "settings": {"clients": [{"id": uid}], "decryption": "none"},
                    "streamSettings": {
                        "network": "raw",
                        "security": "reality",
                        "realitySettings": {
                            "target": target,
                            "serverNames": ["example.com"],
                            "privateKey": private,
                            "shortIds": ["aabb"],
                        },
                    },
                }
            ],
            "outbounds": [
                {"tag": "deny", "protocol": "blackhole"},
                local("web", target),
                local("dns", "127.0.0.1:" + str(dns.server_address[1])),
            ],
            "routing": {
                "rules": [
                    {
                        "type": "field",
                        "domain": [
                            "full:www.cloudflare.com",
                            "full:www.gstatic.com",
                            "full:worker.example.com",
                            "full:speed.cloudflare.com",
                        ],
                        "outboundTag": "web",
                    },
                    {
                        "type": "field",
                        "network": "udp",
                        "port": "53",
                        "outboundTag": "dns",
                    },
                ]
            },
        }
        log = cleanup.enter_context((tmp / "xray.log").open("w+"))
        with subprocess.Popen(
            [xray, "run", "-c", "stdin:"], stdin=subprocess.PIPE, stdout=log, stderr=log
        ) as server:
            server.stdin.write(json.dumps(cfg).encode())
            server.stdin.close()
            try:
                for _ in range(100):
                    if server.poll() is not None:
                        raise RuntimeError("local Xray failed to start")
                    try:
                        with socket.create_connection(("127.0.0.1", port), 0.1):
                            break
                    except OSError:
                        time.sleep(0.04)
                uri = f"vless://{uid}@127.0.0.1:{port}?security=reality&pbk={public}&sid=aabb&sni=example.com&fp=chrome#Local"
                origin = f"https://127.0.0.1:{https.server_port}"
                options = {
                    "sourceText": "\n".join(
                        [
                            uri,
                            uri + "-alias",
                            origin + "/enabled-feed",
                            "# " + origin + "/disabled-feed",
                        ]
                    ),
                    "countries": "DE",
                    "continuous": False,
                    "requireUdp": True,
                    "speedTest": True,
                    "publish": True,
                    "worker": "https://worker.example.com",
                    "readToken": secrets.token_urlsafe(32),
                    "writeToken": write_token,
                }
                env = {
                    **os.environ,
                    "V2DPI_FINDER_DATA": work,
                    "CURL_CA_BUNDLE": str(cert),
                    "SSL_CERT_FILE": str(cert),
                }
                output = cleanup.enter_context((tmp / "reports.jsonl").open("w+b"))
                process = subprocess.Popen(
                    [helper, "--find-servers"],
                    stdin=subprocess.PIPE,
                    stdout=output,
                    stderr=subprocess.DEVNULL,
                    env=env,
                )
                try:
                    process.stdin.write(json.dumps(options).encode() + b"\n")
                    process.stdin.flush()
                    process.wait(timeout=85)
                    output.seek(0)
                    reports = [json.loads(line) for line in output]
                    assert any(r["phase"] == "Проверка · Local" and r["tested"] == 0
                               and r["candidates"] == 1 for r in reports)
                    assert any(r["phase"] == "Повторная проверка · Local" and r["tested"] == 1
                               for r in reports)
                    last = reports[-1]
                    if (
                        process.returncode
                        or not last["done"]
                        or last["sourcesFailed"] != 0
                        or last["candidates"] != 1
                        or len(last["servers"]) != 1
                    ):
                        log.seek(0)
                        raise AssertionError(
                            (
                                last["phase"],
                                last["error"],
                                last.get("lastFailure"),
                                requests,
                                log.read()[-1800:],
                            )
                        )
                    assert (
                        requests.count("/enabled-feed") == 1
                        and "/disabled-feed" not in requests
                    )
                    found = last["servers"][0]
                    assert (
                        found["uri"] == uri
                        and found["country"] == "DE"
                        and found["exitIp"] == "192.0.2.41"
                    )
                    assert found["downloadMbps"] > 0 and found["uploadMbps"] > 0
                    assert (
                        len(writes) == 1
                        and writes[0]["version"] == 1
                        and writes[0]["configs"]
                        == [
                            {
                                "uri": uri,
                                "role": "main",
                                "checked_at": found["checkedAt"],
                            }
                        ]
                    )
                    print(
                        "PASS: enabled source URLs only, real Xray REALITY, verified HTTPS, UDP, bandwidth, exit country, deduplication and private Worker PUT"
                    )
                finally:
                    if process.poll() is None:
                        try:
                            os.killpg(process.pid, signal.SIGKILL)
                        except ProcessLookupError:
                            process.kill()
                    process.wait()
                    process.stdin.close()
            finally:
                server.terminate()


if __name__ == "__main__":
    main()
