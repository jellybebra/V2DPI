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
	"testing"
	"testing/synctest"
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

func TestFailoverRequiresPassingTheLatestCheck(t *testing.T) {
	for _, tc := range []struct {
		name        string
		lastHealthy bool
		want        int
	}{
		{"skip failed backup", true, 3},
		{"close when all checks failed", false, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := priorityPolicy{members: make([]memberHealth, 3)}
			now := time.Now()
			p.choose(now, []bool{true, true, true})
			p.choose(now.Add(10*time.Second), []bool{true, true, true})
			if got := p.choose(now.Add(20*time.Second), []bool{false, true, true}); got != 1 {
				t.Fatalf("first failure displaced the primary: got %d", got)
			}
			if got := p.choose(now.Add(30*time.Second), []bool{false, false, tc.lastHealthy}); got != tc.want {
				t.Fatalf("after two primary failures: got %d, want %d", got, tc.want)
			}
		})
	}
}

func TestPriorityStartup(t *testing.T) {
	for _, tc := range []struct {
		name            string
		primary, backup bool
		want            int32
	}{
		{"prefer primary even if backup replies first", true, true, 1},
		{"use confirmed backup after primary fails", false, true, 2},
		{"no healthy route", false, false, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			primary := make(chan bool)
			backup := make(chan bool)
			last := make(chan bool)
			replies := []chan bool{primary, backup, last}
			route := newPoolRoute()
			go monitorPool(ctx, []poolMember{{Socks: 1}, {Socks: 2}, {Socks: 3}}, func(port uint16) bool {
				select {
				case ok := <-replies[port-1]:
					return ok
				case <-ctx.Done():
					return false
				}
			}, route)

			waiter := make(chan int32, 1)
			go func() { waiter <- route.selected() }()
			backup <- tc.backup
			select {
			case <-route.startupDone:
				t.Fatal("selected backup before primary finished")
			default:
			}
			primary <- tc.primary
			if tc.want == 0 {
				last <- false
			}
			select {
			case got := <-waiter:
				if got != tc.want || route.active.Load() != tc.want {
					t.Fatalf("got %d, want %d", got, tc.want)
				}
			case <-time.After(2 * time.Second):
				t.Fatal("startup waited for a lower-ranked backup or another round")
			}
		})
	}
}

func TestPriorityStartupDeadline(t *testing.T) {
	for _, tc := range []struct {
		name  string
		delay [3]time.Duration
		pass  [3]bool
		want  int32
		at    time.Duration
	}{
		{"prefer primary within grace", [3]time.Duration{1100, 100, 50}, [3]bool{true, true, true}, 1, 1100},
		{"best healthy backup wins, late primary stays on probation", [3]time.Duration{6000, 800, 100}, [3]bool{true, true, true}, 2, 1200},
		{"second also stalled", [3]time.Duration{6000, 5000, 100}, [3]bool{false, true, true}, 3, 1200},
		{"higher priorities ruled out early", [3]time.Duration{400, 200, 100}, [3]bool{false, false, true}, 3, 400},
		{"deadline with no winner waits for success", [3]time.Duration{6000, 1600, 100}, [3]bool{false, true, false}, 2, 1600},
		{"never use unconfirmed route", [3]time.Duration{6000, 500, 300}, [3]bool{}, 0, 6000},
	} {
		t.Run(tc.name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				ctx, cancel := context.WithCancel(context.Background())
				defer cancel()
				start := time.Now()
				route := newPoolRoute()
				go monitorPool(ctx, []poolMember{{Socks: 1}, {Socks: 2}, {Socks: 3}}, func(port uint16) bool {
					time.Sleep(tc.delay[port-1] * time.Millisecond)
					return tc.pass[port-1]
				}, route)
				got := route.selected()
				if took := time.Since(start); got != tc.want || took != tc.at*time.Millisecond {
					t.Fatalf("selected %d after %v, want %d after %d ms", got, took, tc.want, tc.at)
				}
				time.Sleep(time.Until(start.Add(7 * time.Second)))
				if got := route.active.Load(); got != tc.want {
					t.Fatalf("late result displaced selected route with %d", got)
				}
			})
		})
	}
}

func TestPriorityStartupCancelled(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		route := newPoolRoute()
		go monitorPool(ctx, []poolMember{{Socks: 1}, {Socks: 2}}, func(port uint16) bool {
			if port == 1 {
				<-ctx.Done()
				return false
			}
			return true
		}, route)
		synctest.Wait()
		cancel()
		if got := route.selected(); got != 0 {
			t.Fatalf("cancelled route %d", got)
		}
	})
}

func TestFirstSOCKSHandshakeSurvivesStartup(t *testing.T) {
	upstream, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer upstream.Close()
	go func() {
		c, err := upstream.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		var hello [3]byte
		if _, err := io.ReadFull(c, hello[:]); err == nil && hello == [3]byte{5, 1, 0} {
			c.Write([]byte{5, 0})
		}
	}()

	route := newPoolRoute()
	members := []poolMember{{Socks: uint16(upstream.Addr().(*net.TCPAddr).Port)}}
	client, gateway := net.Pipe()
	defer client.Close()
	client.SetDeadline(time.Now().Add(2 * time.Second))
	go func() { defer gateway.Close(); routeClient(gateway, members, route) }()
	// net.Pipe.Write returns only after the gateway consumes the version byte.
	if _, err := client.Write([]byte{5}); err != nil {
		t.Fatal(err)
	}
	route.active.Store(1)
	close(route.startupDone)
	if _, err := client.Write([]byte{1, 0}); err != nil {
		t.Fatal(err)
	}
	var reply [2]byte
	if _, err := io.ReadFull(client, reply[:]); err != nil || reply != [2]byte{5, 0} {
		t.Fatalf("first handshake: reply %x, err %v", reply, err)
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
		route := newPoolRoute()
		route.active.Store(sample.index)
		client, server := net.Pipe()
		go func() { defer server.Close(); routeClient(server, nil, route) }()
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
	// Production starts the priority gateway after Xray has bound its inbounds.
	for _, port := range []uint16{uint16(ports[0]), uint16(ports[1]), gateway.Members[0].Socks, gateway.Members[1].Socks} {
		started := false
		for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); {
			c, err := net.DialTimeout("tcp4", loopback(port), 200*time.Millisecond)
			if err == nil {
				c.Close()
				started = true
				break
			}
			time.Sleep(10 * time.Millisecond)
		}
		if !started {
			t.Fatalf("Xray did not open port %d", port)
		}
	}
	startedAt := time.Now()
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
	wait(1, 5*time.Second)
	forward(true)
	t.Logf("cold start through first successful HTTPS and UDP requests: %s", time.Since(startedAt))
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
