package main

import (
	"context"
	"io"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/miekg/dns"
)

// Only these web assets stalled on the regional Akamai pools. Game content,
// avatars and video retain their original DNS answers.
var steamAssets = map[string]string{
	"cdn.akamai.steamstatic.com":       "/steam/apps/730/library_600x900.jpg",
	"shared.akamai.steamstatic.com":    "/store_item_assets/steam/apps/730/library_600x900.jpg",
	"store.akamai.steamstatic.com":     "/public/shared/javascript/jquery-1.11.1.min.js",
	"community.akamai.steamstatic.com": "/public/shared/javascript/jquery-1.11.1.min.js",
}

type steamEdges struct {
	probe func(context.Context, string, string) bool
	hosts sync.Map // bounded by steamAssets
}

type steamEdge struct {
	sync.Mutex
	ip      string
	expires time.Time
}

func steamProbe(d *net.Dialer) func(context.Context, string, string) bool {
	return func(ctx context.Context, host, ip string) bool {
		// Pin only the socket. Certificate verification and SNI use the real host.
		transport := &http.Transport{DisableKeepAlives: true, DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			return d.DialContext(ctx, "tcp4", net.JoinHostPort(ip, "443"))
		}}
		req, err := http.NewRequestWithContext(ctx, "GET", "https://"+host+steamAssets[host], nil)
		if err != nil {
			return false
		}
		req.Header.Set("Range", "bytes=0-32767")
		r, err := transport.RoundTrip(req)
		if err != nil {
			return false
		}
		defer r.Body.Close()
		if r.StatusCode != http.StatusOK && r.StatusCode != http.StatusPartialContent {
			return false
		}
		_, err = io.CopyN(io.Discard, r.Body, 32768)
		return err == nil
	}
}

func (s *steamEdges) choose(ctx context.Context, host string) string {
	v, _ := s.hosts.LoadOrStore(host, &steamEdge{})
	edge := v.(*steamEdge)
	edge.Lock()
	defer edge.Unlock()
	if time.Now().Before(edge.expires) {
		return edge.ip
	}
	edge.ip = ""
	edge.expires = time.Now().Add(time.Minute)
	for _, ip := range []string{"164.215.74.25", "164.215.74.26", "164.215.74.24"} {
		attempt, cancel := context.WithTimeout(ctx, 800*time.Millisecond)
		ok := s.probe(attempt, host, ip)
		cancel()
		if ok {
			edge.ip = ip
			edge.expires = time.Now().Add(15 * time.Minute)
			break
		}
	}
	return edge.ip
}

func (s *steamEdges) apply(ctx context.Context, answer *dns.Msg) {
	if s.probe == nil || answer.Rcode != dns.RcodeSuccess || len(answer.Question) != 1 ||
		answer.Question[0].Qtype != dns.TypeA || answer.Question[0].Qclass != dns.ClassINET {
		return
	}
	host := strings.ToLower(strings.TrimSuffix(answer.Question[0].Name, "."))
	if _, ok := steamAssets[host]; !ok {
		return
	}
	// Shared assets may arrive through two CNAMEs. Publish the checked
	// address only under the Steam name, never under a shared CDN alias.
	ttl := uint32(60)
	affected := false
	for _, rr := range answer.Answer {
		ttl = min(ttl, rr.Header().Ttl)
		a, ok := rr.(*dns.A)
		if !ok {
			continue
		}
		ip := a.A.String()
		if strings.HasPrefix(ip, "184.51.252.") || strings.HasPrefix(ip, "2.19.183.") {
			affected = true
		}
	}
	if !affected {
		return
	}
	ip := s.choose(ctx, host)
	if ip == "" {
		return
	}
	answer.Answer = []dns.RR{&dns.A{
		Hdr: dns.RR_Header{Name: answer.Question[0].Name, Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: ttl},
		A:   net.ParseIP(ip),
	}}
	answer.AuthenticatedData = false
}
