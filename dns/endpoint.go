package main

import (
	"context"
	"errors"
	"net"
	"time"

	"github.com/miekg/dns"
)

// Only VLESS endpoint lookups may use the access network's DNS.
func (s *selector) resolveEndpoint(ctx context.Context, host string) (*dns.A, error) {
	name := dns.Fqdn(host)
	q := new(dns.Msg).SetQuestion(name, dns.TypeA)
	answer, err := s.query(ctx, q, false)
	if err == nil {
		for _, rr := range answer.Answer {
			if a, ok := rr.(*dns.A); ok {
				return a, nil
			}
		}
		return nil, errors.New("no endpoint A record")
	}
	fallback, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	ip, fallbackErr := s.endpointFallback(fallback, name)
	if fallbackErr != nil {
		return nil, errors.Join(err, fallbackErr)
	}
	return &dns.A{Hdr: dns.RR_Header{Name: name, Rrtype: dns.TypeA, Class: dns.ClassINET, Ttl: 30}, A: ip}, nil
}

func lookupInterfaceIPv4(ctx context.Context, dev *net.Interface, dialer *net.Dialer, name string) (net.IP, error) {
	servers, err := interfaceDNS(ctx, dev)
	if err != nil {
		return nil, err
	}
	var lastErr error
	for _, server := range servers {
		if server.To4() == nil || server.IsLoopback() || server.IsUnspecified() {
			continue
		}
		// Pin both the destination and the interface even when a TUN is installed.
		addr := net.JoinHostPort(server.String(), "53")
		resolver := net.Resolver{PreferGo: true, Dial: func(ctx context.Context, network, _ string) (net.Conn, error) {
			return dialer.DialContext(ctx, network+"4", addr)
		}}
		attempt, cancel := context.WithTimeout(ctx, 1500*time.Millisecond)
		addrs, err := resolver.LookupIP(attempt, "ip4", name)
		cancel()
		if err == nil && len(addrs) > 0 {
			return addrs[0].To4(), nil
		}
		lastErr = err
	}
	return nil, errors.Join(errors.New("physical interface DNS unavailable"), lastErr)
}
