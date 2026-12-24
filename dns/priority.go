package main

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"strconv"
	"sync"
	"sync/atomic"
	"time"

	"github.com/miekg/dns"
)

type poolMember struct {
	Socks, Dial, Port uint16
	Host              string
}

type poolConfig struct {
	Listen  uint16
	Fast    bool
	Members []poolMember
}

func loopback(port uint16) string { return net.JoinHostPort("127.0.0.1", strconv.Itoa(int(port))) }

// Recovered higher-priority servers must stay healthy for a full minute.
type memberHealth struct {
	eligible            bool
	successes, failures int
	since               time.Time
}

func (h *memberHealth) observe(now time.Time, healthy bool) {
	if healthy {
		h.failures = 0
		if h.successes == 0 {
			h.since = now
		}
		h.successes = min(2, h.successes+1)
		if h.successes == 2 {
			h.eligible = true
		}
	} else {
		h.successes = 0
		h.since = time.Time{}
		h.failures = min(2, h.failures+1)
		if h.failures == 2 {
			h.eligible = false
		}
	}
}

type priorityPolicy struct {
	active  int // 1-based, zero means all routes are closed
	members []memberHealth
}

func (p *priorityPolicy) choose(now time.Time, healthy []bool) int {
	for i, ok := range healthy {
		p.members[i].observe(now, ok)
	}
	if p.active != 0 && !p.members[p.active-1].eligible {
		p.active = 0
	}
	for i, h := range p.members {
		if i+1 == p.active {
			break
		}
		// One missed check is tolerable only for the current route.
		if !h.eligible || !healthy[i] {
			continue
		}
		if p.active == 0 || now.Sub(h.since) >= time.Minute {
			p.active = i + 1
			break
		}
	}
	return p.active
}

func bridge(a, b net.Conn) {
	defer b.Close()
	done := make(chan struct{})
	go func() {
		_, _ = io.Copy(b, a)
		if c, ok := b.(*net.TCPConn); ok {
			_ = c.CloseWrite()
		}
		close(done)
	}()
	_, _ = io.Copy(a, b)
	if c, ok := a.(*net.TCPConn); ok {
		_ = c.CloseWrite()
	}
	<-done
}

func serveLocal(listener net.Listener, handle func(net.Conn)) error {
	for {
		c, err := listener.Accept()
		if err != nil {
			return err
		}
		go func() { defer c.Close(); handle(c) }()
	}
}

type physicalPeer struct {
	member  poolMember
	dialer  *net.Dialer
	dns     *selector
	fast    bool
	mu      sync.Mutex
	ip      net.IP
	expires time.Time
}

func (p *physicalPeer) address() (net.IP, error) {
	if ip := net.ParseIP(p.member.Host); ip != nil {
		return ip, nil
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if time.Now().Before(p.expires) {
		return p.ip, nil
	}
	a, err := p.dns.resolveEndpoint(context.Background(), p.member.Host)
	if err != nil {
		return nil, err
	}
	p.ip = a.A
	p.expires = time.Now().Add(time.Duration(min(a.Hdr.Ttl, 300)) * time.Second)
	return p.ip, nil
}

func (p *physicalPeer) relay(client net.Conn) {
	ip, err := p.address()
	if err != nil {
		return
	}
	address := net.JoinHostPort(ip.String(), strconv.Itoa(int(p.member.Port)))
	limit, attempts := 12*time.Second, 1
	if p.fast {
		limit, attempts = 2*time.Second, 2
	}
	for i := 0; i < attempts; i++ {
		ctx, cancel := context.WithTimeout(context.Background(), limit)
		up, err := p.dialer.DialContext(ctx, "tcp4", address)
		cancel()
		if err == nil {
			bridge(client, up)
			return
		}
		var e net.Error
		if !errors.As(err, &e) || !e.Timeout() {
			return
		}
	}
}

// Xray's loopback SOCKS inbound accepts RFC 1928 UDP packets on its TCP port.
// Keep the UDP ASSOCIATE control connection alive during the probe.
func udpCheck(ctx context.Context, port uint16, resolver netip.AddrPort) bool {
	deadline, _ := ctx.Deadline()
	d := net.Dialer{}
	ctrl, err := d.DialContext(ctx, "tcp4", loopback(port))
	if err != nil {
		return false
	}
	defer ctrl.Close()
	_ = ctrl.SetDeadline(deadline)
	if _, err = ctrl.Write([]byte{5, 1, 0}); err != nil {
		return false
	}
	var method [2]byte
	if _, err = io.ReadFull(ctrl, method[:]); err != nil || method != [2]byte{5, 0} {
		return false
	}
	if _, err = ctrl.Write([]byte{5, 3, 0, 1, 0, 0, 0, 0, 0, 0}); err != nil {
		return false
	}
	var response [10]byte
	if _, err = io.ReadFull(ctrl, response[:]); err != nil || response[0] != 5 || response[1] != 0 || response[3] != 1 {
		return false
	}
	relayPort := binary.BigEndian.Uint16(response[8:])
	socket, err := net.Dial("udp4", loopback(relayPort))
	if err != nil {
		return false
	}
	defer socket.Close()
	_ = socket.SetDeadline(deadline)
	q := new(dns.Msg).SetQuestion("example.com.", dns.TypeA)
	wire, err := q.Pack()
	if err != nil {
		return false
	}
	header := []byte{0, 0, 0, 1}
	header = append(header, resolver.Addr().AsSlice()...)
	header = binary.BigEndian.AppendUint16(header, resolver.Port())
	if _, err = socket.Write(append(header, wire...)); err != nil {
		return false
	}
	buf := make([]byte, 4096)
	n, err := socket.Read(buf)
	if err != nil || n < 22 || string(buf[:10]) != string(header) {
		return false
	}
	var msg dns.Msg
	return msg.Unpack(buf[10:n]) == nil && msg.Response && msg.Id == q.Id && msg.Rcode == dns.RcodeSuccess && len(msg.Answer) > 0
}

type healthTargets struct {
	https []string
	udp   []netip.AddrPort
	roots *x509.CertPool
}

var publicChecks = healthTargets{https: []string{"https://www.gstatic.com/generate_204", "https://www.cloudflare.com/cdn-cgi/trace"}, udp: []netip.AddrPort{netip.MustParseAddrPort("1.1.1.1:53"), netip.MustParseAddrPort("8.8.8.8:53")}}

func (h healthTargets) healthy(port uint16) bool {
	u := url.URL{Scheme: "socks5", Host: loopback(port)}
	t := &http.Transport{Proxy: http.ProxyURL(&u), DisableKeepAlives: true, TLSClientConfig: &tls.Config{RootCAs: h.roots}}
	defer t.CloseIdleConnections()
	client := http.Client{Transport: t, Timeout: 3 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	ok := false
	for _, target := range h.https {
		r, err := client.Get(target)
		if err != nil {
			continue
		}
		r.Body.Close()
		if r.StatusCode == 204 || r.StatusCode == 200 {
			ok = true
			break
		}
	}
	if !ok {
		return false
	}
	for _, resolver := range h.udp {
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		ok := udpCheck(ctx, port, resolver)
		cancel()
		if ok {
			return true
		}
	}
	return false
}

// Keep connections arriving during the first health check long enough to use
// its result. Once that check finishes, an empty pool rejects new traffic.
type poolRoute struct {
	active      atomic.Int32
	startupDone chan struct{}
	waiters     chan struct{}
}

func newPoolRoute() *poolRoute {
	return &poolRoute{startupDone: make(chan struct{}), waiters: make(chan struct{}, 128)}
}

func (r *poolRoute) selected() int32 {
	if index := r.active.Load(); index != 0 {
		return index
	}
	select {
	case r.waiters <- struct{}{}:
		defer func() { <-r.waiters }()
	case <-r.startupDone:
		return r.active.Load()
	default:
		return 0
	}
	<-r.startupDone
	return r.active.Load()
}

// Allow a normally responsive preferred route to win without making the first
// client wait for a stalled health check to exhaust every HTTPS/UDP timeout.
const startupPriorityWindow = 1200 * time.Millisecond

type probeResult struct {
	index int
	ok    bool
}

func monitorPool(ctx context.Context, members []poolMember, check func(uint16) bool, route *poolRoute) {
	policy := priorityPolicy{members: make([]memberHealth, len(members))}
	ticks := time.NewTicker(10 * time.Second)
	defer ticks.Stop()
	finishStartup := sync.OnceFunc(func() { close(route.startupDone) })
	defer finishStartup()
	hasConnected := false
	for {
		var grace <-chan time.Time
		if !hasConnected {
			grace = time.After(startupPriorityWindow)
		}
		results := make(chan probeResult, len(members))
		for i, m := range members {
			go func() { results <- probeResult{i, check(m.Socks)} }()
		}
		healthy := make([]bool, len(members))
		answered := make([]bool, len(members))
		best, pending := len(members), 0
		for left := len(members); left > 0; {
			select {
			case <-ctx.Done():
				return
			case <-grace:
				// Stop waiting for higher priorities. Still require a successful check.
				grace = nil
				pending = len(members)
			case r := <-results:
				left--
				healthy[r.index] = r.ok
				if hasConnected {
					continue
				}
				answered[r.index] = true
				if r.ok {
					best = min(best, r.index)
				}
				for pending < len(members) && answered[pending] {
					pending++
				}
			}
			// Before the deadline every higher-ranked server must have answered.
			// Keep collecting late results for the normal recovery policy.
			if best < pending {
				hasConnected = true
				grace = nil
				policy.active = best + 1
				policy.members[best].eligible = true
				route.active.Store(int32(policy.active))
				finishStartup()
			}
		}
		route.active.Store(int32(policy.choose(time.Now(), healthy)))
		finishStartup()
		select {
		case <-ctx.Done():
			return
		case <-ticks.C:
		}
	}
}

func routeClient(c net.Conn, members []poolMember, route *poolRoute) {
	_ = c.SetReadDeadline(time.Now().Add(5 * time.Second))
	var first [1]byte
	if _, err := io.ReadFull(c, first[:]); err != nil {
		return
	}
	_ = c.SetReadDeadline(time.Time{})
	if first[0] == 0xfe {
		selected := route.active.Load()
		if selected < 0xff {
			_, _ = c.Write([]byte{byte(selected)})
		} else {
			_, _ = c.Write(binary.BigEndian.AppendUint32([]byte{0xff}, uint32(selected)))
		}
		return
	}
	if first[0] != 5 {
		return
	}
	selected := route.selected()
	if selected == 0 {
		return
	}
	up, err := net.DialTimeout("tcp4", loopback(members[selected-1].Socks), time.Second)
	if err != nil {
		return
	}
	if _, err = up.Write(first[:]); err != nil {
		up.Close()
		return
	}
	bridge(c, up)
}

func runPriority(iface string, input io.Reader) error {
	var conf poolConfig
	if err := json.NewDecoder(io.LimitReader(input, 2<<20)).Decode(&conf); err != nil {
		return err
	}
	if len(conf.Members) < 2 || conf.Listen == 0 {
		return errors.New("invalid priority pool")
	}
	return servePool(context.Background(), iface, conf, publicChecks.healthy)
}

func servePool(ctx context.Context, iface string, conf poolConfig, check func(uint16) bool) error {
	dev, err := net.InterfaceByName(iface)
	if err != nil {
		return err
	}
	resolver, err := newSelector(iface)
	if err != nil {
		return err
	}
	main, err := net.Listen("tcp4", loopback(conf.Listen))
	if err != nil {
		return err
	}
	defer main.Close()
	errorsCh := make(chan error, len(conf.Members)+1)
	for _, m := range conf.Members {
		if m.Port == 0 || m.Dial == 0 || m.Socks == 0 || m.Host == "" {
			return errors.New("invalid pool member")
		}
		l, err := net.Listen("tcp4", loopback(m.Dial))
		if err != nil {
			return err
		}
		defer l.Close()
		peer := &physicalPeer{member: m, dialer: physicalDialer(dev.Index), dns: resolver, fast: conf.Fast}
		go func() { errorsCh <- serveLocal(l, peer.relay) }()
	}
	route := newPoolRoute()
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	go monitorPool(ctx, conf.Members, check, route)
	go func() { errorsCh <- serveLocal(main, func(c net.Conn) { routeClient(c, conf.Members, route) }) }()
	fmt.Fprintln(os.Stderr, "V2DPI priority ready")
	select {
	case err := <-errorsCh:
		return err
	case <-ctx.Done():
		return nil
	}
}
