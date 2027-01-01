package main

import (
	"context"
	"net"
	"testing"
	"time"

	"github.com/miekg/dns"
)

func TestSteamEdges(t *testing.T) {
	const host = "shared.akamai.steamstatic.com"
	calls := 0
	edges := steamEdges{probe: func(ctx context.Context, h, ip string) bool {
		calls++
		if _, ok := ctx.Deadline(); !ok || h != host {
			t.Fatalf("unexpected probe %s", h)
		}
		return ip == "164.215.74.26"
	}}
	resolve := func(name string, ips ...string) *dns.Msg {
		q := new(dns.Msg).SetQuestion(dns.Fqdn(name), dns.TypeA)
		a := new(dns.Msg).SetReply(q)
		a.AuthenticatedData = true
		for _, ip := range ips {
			a.Answer = append(a.Answer, &dns.A{Hdr: dns.RR_Header{Name: q.Question[0].Name, Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: 30}, A: net.ParseIP(ip)})
		}
		edges.apply(context.Background(), a)
		return a
	}
	resolve("avatars.akamai.steamstatic.com", "184.51.252.193")
	resolve("cdn.steamcontent.com", "184.51.252.193")
	resolve(host, "192.0.2.1")
	if calls != 0 {
		t.Fatal("unrelated name or pool triggered a probe")
	}
	for range 2 {
		a := resolve(host, "184.51.252.193", "2.19.183.169", "192.0.2.1")
		if calls != 2 || a.AuthenticatedData || len(a.Answer) != 1 || a.Answer[0].(*dns.A).A.String() != "164.215.74.26" ||
			a.Answer[0].Header().Ttl != 30 {
			t.Fatalf("unexpected selection after %d probes: %v", calls, a)
		}
	}
	q := new(dns.Msg).SetQuestion(dns.Fqdn(host), dns.TypeA)
	a := new(dns.Msg).SetReply(q)
	a.Answer = []dns.RR{
		&dns.CNAME{Hdr: dns.RR_Header{Name: dns.Fqdn(host), Rrtype: dns.TypeCNAME, Class: dns.ClassINET, Ttl: 10}, Target: "pool.example."},
		&dns.A{Hdr: dns.RR_Header{Name: "pool.example.", Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: 120}, A: net.ParseIP("184.51.252.193")},
	}
	edges.apply(context.Background(), a)
	if len(a.Answer) != 1 || a.Answer[0].Header().Name != dns.Fqdn(host) || a.Answer[0].Header().Ttl != 10 {
		t.Fatalf("unexpected CNAME replacement: %v", a)
	}
	v, _ := edges.hosts.Load(host)
	v.(*steamEdge).expires = time.Time{}
	edges.probe = func(context.Context, string, string) bool { calls++; return false }
	for range 2 {
		a := resolve(host, "184.51.252.193")
		if calls != 5 || !a.AuthenticatedData || a.Answer[0].(*dns.A).A.String() != "184.51.252.193" {
			t.Fatalf("expected ordinary DNS after failed checks: %v", a)
		}
	}
}
