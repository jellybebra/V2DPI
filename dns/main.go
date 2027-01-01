// Local upstream for sing-box. Direct DoH sockets stay on the selected physical interface.
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"slices"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/miekg/dns"
)

var aliases = map[string]string{
	"64.29.17.3": "64.29.17.195", "64.29.17.67": "64.29.17.195", "64.29.17.131": "64.29.17.195",
	"216.198.79.3": "216.198.79.195", "216.198.79.67": "216.198.79.195", "216.198.79.131": "216.198.79.195",
}

type selector struct {
	client             *http.Client
	cloudflare, google string
	steam              steamEdges
	firstFailure       sync.Once
	endpointFallback   func(context.Context, string) (net.IP, error)
}

func newSelector(iface string) (*selector, error) {
	dev, err := net.InterfaceByName(iface)
	if err != nil {
		return nil, err
	}
	d := physicalDialer(dev.Index)
	transport := &http.Transport{DialContext: d.DialContext, ForceAttemptHTTP2: true, MaxIdleConnsPerHost: 8}
	return &selector{client: &http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }},
		endpointFallback: func(ctx context.Context, host string) (net.IP, error) {
			return lookupInterfaceIPv4(ctx, dev, d, host)
		},
		cloudflare: "https://1.1.1.1/dns-query", google: "https://8.8.8.8/dns-query",
		steam: steamEdges{probe: steamProbe(d)}}, nil
}

func physicalDialer(index int) *net.Dialer {
	return &net.Dialer{Control: func(network, address string, c syscall.RawConn) error {
		var bindErr error
		err := c.Control(func(fd uintptr) { bindErr = bindInterface(fd, index) })
		return errors.Join(err, bindErr)
	}}
}

// The regional Akamai edges can stall after the first few KB of a Steam page.
// Google DoH honors an empty ECS prefix and selects a different pool. Keep
// Cloudflare as fallback and let DNS refresh the edge addresses normally.
func steamWebQuery(q *dns.Msg) bool {
	if len(q.Question) != 1 || q.Question[0].Qtype != dns.TypeA || q.Question[0].Qclass != dns.ClassINET {
		return false
	}
	name := q.Question[0].Name
	return dns.IsSubDomain("store.steampowered.com.", name) || dns.IsSubDomain("steamcommunity.com.", name)
}

func withoutClientSubnet(q *dns.Msg) *dns.Msg {
	q = q.Copy()
	if q.IsEdns0() == nil {
		q.SetEdns0(1232, false)
	}
	opt := q.IsEdns0()
	opt.Option = slices.DeleteFunc(opt.Option, func(o dns.EDNS0) bool { return o.Option() == dns.EDNS0SUBNET })
	opt.Option = append(opt.Option, &dns.EDNS0_SUBNET{Code: dns.EDNS0SUBNET, Family: 1, Address: net.IPv4zero})
	return q
}

func (s *selector) query(ctx context.Context, q *dns.Msg, rewrite bool) (*dns.Msg, error) {
	servers := [2]string{s.cloudflare, s.google}
	steam := rewrite && steamWebQuery(q)
	hadEDNS := q.IsEdns0() != nil
	if steam {
		q = withoutClientSubnet(q)
		servers = [2]string{s.google, s.cloudflare}
	}
	wire, err := q.Pack()
	if err != nil {
		return nil, err
	}
	var failures []error
	for i, url := range servers {
		if url == "" {
			continue
		}
		limit := 4 * time.Second
		if i == 0 {
			limit = time.Second
		}
		attempt, cancel := context.WithTimeout(ctx, limit)
		answer, err := s.exchange(attempt, url, wire, q)
		cancel()
		if err != nil {
			failures = append(failures, fmt.Errorf("%s: %w", url, err))
			continue
		}
		if steam && !hadEDNS {
			answer.Extra = slices.DeleteFunc(answer.Extra, func(rr dns.RR) bool { return rr.Header().Rrtype == dns.TypeOPT })
		}
		if rewrite {
			s.steam.apply(ctx, answer)
			for _, rr := range answer.Answer {
				if a, ok := rr.(*dns.A); ok {
					if ip, ok := aliases[a.A.String()]; ok {
						a.A = net.ParseIP(ip)
						answer.AuthenticatedData = false
					}
				}
			}
		}
		return answer, nil
	}
	return nil, fmt.Errorf("direct DoH: %w", errors.Join(failures...))
}

func (s *selector) exchange(ctx context.Context, url string, wire []byte, q *dns.Msg) (*dns.Msg, error) {
	req, err := http.NewRequestWithContext(ctx, "POST", url, bytes.NewReader(wire))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/dns-message")
	req.Header.Set("Accept", "application/dns-message")
	resp, err := s.client.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != 200 {
		return nil, fmt.Errorf("DoH HTTP %d", resp.StatusCode)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, 65536))
	if err != nil {
		return nil, err
	}
	a := new(dns.Msg)
	if err = a.Unpack(body); err != nil {
		return nil, err
	}
	if !a.Response || a.Id != q.Id || len(a.Question) != 1 || a.Question[0].Qclass != q.Question[0].Qclass || a.Question[0].Qtype != q.Question[0].Qtype || !strings.EqualFold(a.Question[0].Name, q.Question[0].Name) || a.Truncated || a.Rcode == dns.RcodeServerFailure {
		return nil, errors.New("invalid DNS response")
	}
	return a, nil
}
func (s *selector) ServeDNS(w dns.ResponseWriter, q *dns.Msg) {
	var a *dns.Msg
	if len(q.Question) == 1 {
		var err error
		a, err = s.query(context.Background(), q, true)
		if err != nil {
			s.firstFailure.Do(func() { fmt.Fprintln(os.Stderr, "DoH:", strings.ReplaceAll(err.Error(), "\n", " / ")) })
		}
	}
	if a == nil {
		a = new(dns.Msg).SetRcode(q, dns.RcodeServerFailure)
	}
	_ = w.WriteMsg(a)
}
func main() {
	iface := flag.String("interface", "", "physical interface")
	port := flag.Uint("port", 0, "loopback DNS port")
	name := flag.String("resolve", "", "resolve an endpoint before starting TUN")
	priority := flag.Bool("priority", false, "serve ordered VLESS pool on loopback")
	udpPort := flag.Uint("check-udp", 0, "check UDP through a local SOCKS server")
	warpFile := flag.String("warp-config", "", "emit private MASQUE configuration for the network worker")
	dpi := flag.Int("dpi-port", 0, "local DPI broker port")
	telegram := flag.Bool("telegram-ws", false, "serve Telegram MTProto over WebSocket")

	flag.Parse()
	if *telegram {
		var conf struct {
			Port         uint16
			Fallback     string
			RecoverFiles bool
		}
		if err := json.NewDecoder(os.Stdin).Decode(&conf); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		if err := runTelegram(*iface, conf.Port, conf.Fallback, conf.RecoverFiles); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		return
	}
	if *warpFile != "" {
		if err := warpConfig(*warpFile, *dpi, int(*port), os.Stdout); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		return
	}
	if *udpPort != 0 {
		if *udpPort <= 65535 {
			for _, resolver := range publicChecks.udp {
				ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
				ok := udpCheck(ctx, uint16(*udpPort), resolver)
				cancel()
				if ok {
					return
				}
			}
		}
		os.Exit(1)
	}
	if *priority {
		if err := runPriority(*iface, os.Stdin); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		return
	}
	s, err := newSelector(*iface)
	if err == nil && *name != "" {
		var address *dns.A
		address, err = s.resolveEndpoint(context.Background(), *name)
		if err == nil {
			fmt.Println(address.A)
			return
		}
	} else if err == nil && *port > 0 && *port <= 65535 {
		server := dns.Server{Addr: fmt.Sprintf("127.0.0.1:%d", *port), Net: "tcp", Handler: s, NotifyStartedFunc: func() { fmt.Fprintln(os.Stderr, "V2DPI DNS ready") }}
		err = server.ListenAndServe()
	} else if err == nil {
		err = errors.New("missing port")
	}
	fmt.Fprintln(os.Stderr, err)
	os.Exit(1)
}
