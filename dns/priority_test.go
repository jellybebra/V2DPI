package main

import (
	"bytes"
	"context"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/miekg/dns"
)

func TestPriorityRecovery(t *testing.T) {
	p := priorityPolicy{members: make([]memberHealth, 3)}
	zero := time.Now()
	for _, c := range []struct {
		second, want int
		up           []bool
	}{
		{0, 0, []bool{true, true, true}}, {10, 1, []bool{true, true, true}},
		{20, 1, []bool{false, true, true}}, {30, 2, []bool{false, true, true}},
		{40, 2, []bool{true, true, true}}, {99, 2, []bool{true, true, true}},
		{100, 1, []bool{true, true, true}}, {110, 1, []bool{false, false, true}},
		{120, 3, []bool{false, false, true}}, {130, 3, []bool{false, false, false}},
		{140, 0, []bool{false, false, false}}, {150, 0, []bool{false, true, true}},
		{160, 2, []bool{false, true, true}},
	} {
		if got := p.choose(zero.Add(time.Duration(c.second)*time.Second), c.up); got != c.want {
			t.Fatalf("at %d: want %d, got %d", c.second, c.want, got)
		}
	}
}

func TestPriorityStatusEncoding(t *testing.T) {
	for _, sample := range []struct {
		index int32
		want  []byte
	}{
		{0, []byte{0}}, {4, []byte{4}}, {254, []byte{254}},
		{255, []byte{255, 0, 0, 0, 255}}, {256, []byte{255, 0, 0, 1, 0}},
	} {
		var active atomic.Int32
		active.Store(sample.index)
		client, server := net.Pipe()
		go func() { defer server.Close(); routeClient(server, nil, &active) }()
		client.SetDeadline(time.Now().Add(time.Second))
		if _, err := client.Write([]byte{0xfe}); err != nil {
			t.Fatal(err)
		}
		got, err := io.ReadAll(client)
		client.Close()
		if err != nil || !bytes.Equal(got, sample.want) {
			t.Fatalf("position %d: got %x, err %v", sample.index, got, err)
		}
	}
}

// Run with V2DPI_TEST_XRAY pointing at the packaged Xray. All HTTPS, VLESS and DNS
// traffic stays on loopback; the CA and every listener belong to this test.
func TestXrayPriorityPool(t *testing.T) {
	xray := os.Getenv("V2DPI_TEST_XRAY")
	if xray == "" {
		t.Skip("set V2DPI_TEST_XRAY to run the real-engine fixture")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	origin := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(204) }))
	defer origin.Close()
	cert := origin.TLS.Certificates[0]
	key, err := x509.MarshalPKCS8PrivateKey(cert.PrivateKey)
	if err != nil {
		t.Fatal(err)
	}
	lines := func(kind string, der []byte) []string {
		return strings.Split(strings.TrimSpace(string(pem.EncodeToMemory(&pem.Block{Type: kind, Bytes: der}))), "\n")
	}
	ca := lines("CERTIFICATE", cert.Certificate[0])
	roots := x509.NewCertPool()
	roots.AddCert(origin.Certificate())
	udp, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	dnsServer := &dns.Server{PacketConn: udp, Handler: dns.HandlerFunc(func(w dns.ResponseWriter, q *dns.Msg) {
		a := new(dns.Msg).SetReply(q)
		a.Answer = []dns.RR{&dns.A{Hdr: dns.RR_Header{Name: q.Question[0].Name, Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: 60}, A: net.IPv4(192, 0, 2, 1)}}
		_ = w.WriteMsg(a)
	})}
	go dnsServer.ActivateAndServe()
	defer dnsServer.Shutdown()
	targets := healthTargets{https: []string{origin.URL}, roots: roots, udp: []netip.AddrPort{udp.LocalAddr().(*net.UDPAddr).AddrPort()}}
	dir := t.TempDir()
	l1, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	l2, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		l1.Close()
		t.Fatal(err)
	}
	ports := []int{l1.Addr().(*net.TCPAddr).Port, l2.Addr().(*net.TCPAddr).Port}
	payload, _ := json.Marshal(ports)
	if err = os.WriteFile(filepath.Join(dir, "ports.json"), payload, 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command("cargo", "test", "--locked", "-p", "v2dpi-profile", "write_priority_fixture", "--", "--ignored")
	cmd.Dir = ".."
	cmd.Env = append(os.Environ(), "V2DPI_POOL_FIXTURE="+dir)
	out, err := cmd.CombinedOutput()
	l1.Close()
	l2.Close()
	if err != nil {
		t.Fatalf("fixture: %v %s", err, out)
	}
	read := func(name string, v any) {
		b, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil {
			t.Fatal(err)
		}
		if err = json.Unmarshal(b, v); err != nil {
			t.Fatal(err)
		}
	}
	type obj = map[string]any
	start := func(config obj) func() {
		b, _ := json.Marshal(config)
		proc := exec.CommandContext(ctx, xray, "run", "-c", "stdin:")
		proc.Stdin = bytes.NewReader(b)
		proc.Stderr = os.Stderr

		if err := proc.Start(); err != nil {
			t.Fatal(err)
		}
		live := true
		stop := func() {
			if live {
				live = false
				_ = proc.Process.Kill()
				_ = proc.Wait()
			}
		}
		t.Cleanup(stop)
		return stop
	}
	server := func(i int) func() {
		return start(obj{"inbounds": []any{obj{"listen": "127.0.0.1", "port": ports[i], "protocol": "vless", "settings": obj{"decryption": "none", "clients": []any{obj{"id": "00000000-0000-4000-8000-000000000001"}}}, "streamSettings": obj{"network": "raw", "security": "tls", "tlsSettings": obj{"certificates": []any{obj{"certificate": ca, "key": lines("PRIVATE KEY", key)}}}}}}, "outbounds": []any{obj{"protocol": "freedom", "settings": obj{"finalRules": []any{obj{"action": "allow", "ip": []string{"127.0.0.1/32"}}}}}}})
	}
	primary, secondary := server(0), server(1)
	var client obj
	read("client.json", &client)
	for _, o := range client["outbounds"].([]any) {
		o.(obj)["streamSettings"].(obj)["tlsSettings"].(obj)["certificates"] = []any{obj{"usage": "verify", "certificate": ca}}
	}
	start(client)
	var gateway poolConfig
	read("gateway.json", &gateway)
	interfaces, _ := net.Interfaces()
	iface := ""
	for _, i := range interfaces {
		if i.Flags&net.FlagLoopback != 0 {
			iface = i.Name
			break
		}
	}
	done := make(chan error, 1)
	go func() { done <- servePool(ctx, iface, gateway, targets.healthy) }()
	defer func() {
		cancel()
		if err := <-done; err != nil {
			t.Errorf("gateway: %v", err)
		}
	}()
	wait := func(want byte, limit time.Duration) {
		t.Helper()
		end := time.Now().Add(limit)
		for time.Now().Before(end) {
			c, err := net.DialTimeout("tcp4", loopback(gateway.Listen), time.Second)
			if err == nil {
				_ = c.SetDeadline(time.Now().Add(time.Second))
				_, _ = c.Write([]byte{0xfe})
				var result [1]byte
				_, err = io.ReadFull(c, result[:])
				c.Close()
				if err == nil && result[0] == want {
					return
				}
			}
			time.Sleep(100 * time.Millisecond)
		}
		t.Fatalf("priority %d did not become active", want)
	}
	forward := func(want bool) {
		t.Helper()
		if got := targets.healthy(gateway.Listen); got != want {
			t.Fatalf("gateway HTTPS + UDP = %v, want %v", got, want)
		}
	}
	wait(1, 38*time.Second)
	forward(true)
	primary()
	wait(2, 38*time.Second)
	forward(true)
	primary = server(0)
	wait(1, 85*time.Second)
	forward(true)
	primary()
	secondary()
	wait(0, 38*time.Second)
	forward(false)
}
