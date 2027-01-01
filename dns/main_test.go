package main

import (
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/miekg/dns"
)

func TestSteamWebDNS(t *testing.T) {
	server := func(ip string, fail bool) *httptest.Server {
		srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			wire, _ := io.ReadAll(r.Body)
			q := new(dns.Msg)
			if err := q.Unpack(wire); err != nil {
				t.Error(err)
				w.WriteHeader(400)
				return
			}
			if fail {
				w.WriteHeader(503)
				return
			}
			a := new(dns.Msg).SetReply(q)
			a.Extra = q.Extra
			a.Answer = []dns.RR{&dns.A{Hdr: dns.RR_Header{Name: q.Question[0].Name, Rrtype: dns.TypeA, Class: dns.ClassINET}, A: net.ParseIP(ip)}}
			wire, _ = a.Pack()
			_, _ = w.Write(wire)
		}))
		t.Cleanup(srv.Close)
		return srv
	}
	s := selector{client: http.DefaultClient, cloudflare: server("192.0.2.1", false).URL, google: server("192.0.2.2", false).URL}
	check := func(q *dns.Msg, rewrite bool, want string) *dns.Msg {
		t.Helper()
		a, err := s.query(context.Background(), q, rewrite)
		if err != nil || len(a.Answer) != 1 || a.Answer[0].(*dns.A).A.String() != want {
			t.Fatalf("%s: want %s, got %v, %v", q.Question[0].Name, want, a, err)
		}
		return a
	}
	q := new(dns.Msg).SetQuestion("Store.SteamPowered.com.", dns.TypeA)
	if check(q, true, "192.0.2.2").IsEdns0() != nil || q.IsEdns0() != nil {
		t.Fatal("added OPT leaked into client response or original query")
	}
	check(q, false, "192.0.2.1")
	for _, host := range []string{"notsteamcommunity.com.", "steamcommunity.com.example.org.", "api.steampowered.com.", "cdn.steamcontent.com."} {
		check(new(dns.Msg).SetQuestion(host, dns.TypeA), true, "192.0.2.1")
	}
	if steamWebQuery(new(dns.Msg).SetQuestion("steamcommunity.com.", dns.TypeAAAA)) {
		t.Fatal("unexpected AAAA override")
	}
	q = new(dns.Msg).SetQuestion("steamcommunity.com.", dns.TypeA).SetEdns0(1232, true)
	q.IsEdns0().Option = []dns.EDNS0{&dns.EDNS0_SUBNET{Code: dns.EDNS0SUBNET, Family: 1, SourceNetmask: 24, Address: net.IPv4(192, 0, 2, 0)}}
	opt := check(q, true, "192.0.2.2").IsEdns0()
	if opt == nil || !opt.Do() || len(opt.Option) != 1 || q.IsEdns0().Option[0].(*dns.EDNS0_SUBNET).SourceNetmask != 24 {
		t.Fatal("incorrect EDNS handling")
	}
	if ecs := opt.Option[0].(*dns.EDNS0_SUBNET); ecs.Family != 1 || ecs.SourceNetmask != 0 || !ecs.Address.IsUnspecified() {
		t.Fatalf("unexpected ECS: %v", ecs)
	}
	s.google = server("", true).URL
	check(q, true, "192.0.2.1")
}

func TestPerQueryFallbackAndAliases(t *testing.T) {
	primaryCalls := 0
	primary := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		primaryCalls++
		w.WriteHeader(503)
	}))
	defer primary.Close()
	backup := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		data, _ := io.ReadAll(r.Body)
		q := new(dns.Msg)
		_ = q.Unpack(data)
		a := new(dns.Msg).SetReply(q)
		a.Answer = []dns.RR{&dns.A{Hdr: dns.RR_Header{Name: q.Question[0].Name, Rrtype: dns.TypeA, Class: dns.ClassINET}, A: net.ParseIP("64.29.17.67")}}
		wire, _ := a.Pack()
		_, _ = w.Write(wire)
	}))
	defer backup.Close()
	s := selector{client: http.DefaultClient, cloudflare: primary.URL, google: backup.URL}
	for _, rewrite := range []bool{true, false, true} {
		a, err := s.query(context.Background(), new(dns.Msg).SetQuestion("example.com.", dns.TypeA), rewrite)
		if err != nil {
			t.Fatal(err)
		}
		expected := "64.29.17.67"
		if rewrite {
			expected = "64.29.17.195"
		}
		if ip := a.Answer[0].(*dns.A).A.String(); ip != expected {
			t.Fatalf("got %s, want %s", ip, expected)
		}
	}
	if primaryCalls != 3 {
		t.Fatalf("primary attempts = %d", primaryCalls)
	}
}

func TestOnlyEndpointResolutionFallsBackToNetworkDNS(t *testing.T) {
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusServiceUnavailable) }))
	defer upstream.Close()
	calls := 0
	s := selector{client: upstream.Client(), cloudflare: upstream.URL, endpointFallback: func(ctx context.Context, name string) (net.IP, error) {
		calls++
		if name != "vpn.example.com." {
			t.Fatalf("unexpected fallback name %q", name)
		}
		if _, ok := ctx.Deadline(); !ok {
			t.Fatal("missing fallback deadline")
		}
		return net.IPv4(192, 0, 2, 3), nil
	}}
	a, err := s.resolveEndpoint(context.Background(), "vpn.example.com")
	if err != nil || !a.A.Equal(net.IPv4(192, 0, 2, 3)) {
		t.Fatalf("unexpected answer %v, %v", a, err)
	}
	if _, err = s.query(context.Background(), new(dns.Msg).SetQuestion("www.example.com.", dns.TypeA), true); err == nil || calls != 1 {
		t.Fatalf("ordinary DNS fallback calls %d, error %v", calls, err)
	}
}
