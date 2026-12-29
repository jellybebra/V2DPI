// Transparent Telegram Desktop transport behind the tunnel's local SOCKS outbound.
package main

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"crypto/tls"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/netip"
	"os"
	"strconv"
	"sync"
	"time"

	"golang.org/x/net/proxy"
	"golang.org/x/net/websocket"
)

var telegramRanges = []netip.Prefix{
	netip.MustParsePrefix("91.108.56.0/22"), netip.MustParsePrefix("91.108.4.0/22"),
	netip.MustParsePrefix("91.108.8.0/22"), netip.MustParsePrefix("91.108.16.0/22"),
	netip.MustParsePrefix("91.108.12.0/22"), netip.MustParsePrefix("149.154.160.0/20"),
	netip.MustParsePrefix("91.105.192.0/23"), netip.MustParsePrefix("91.108.20.0/22"),
	netip.MustParsePrefix("185.76.151.0/24"), netip.MustParsePrefix("95.161.76.100/32"),
}

// sing-box supplies the destination as an IPv4 literal. Never expose a general proxy.
func telegramDestination(c net.Conn) (netip.AddrPort, error) {
	var hello [2]byte
	if _, err := io.ReadFull(c, hello[:]); err != nil || hello[0] != 5 {
		return netip.AddrPort{}, errors.New("invalid SOCKS greeting")
	}
	methods := make([]byte, hello[1])
	if _, err := io.ReadFull(c, methods); err != nil || !bytes.Contains(methods, []byte{0}) {
		c.Write([]byte{5, 255})
		return netip.AddrPort{}, errors.New("unsupported SOCKS authentication")
	}
	if _, err := c.Write([]byte{5, 0}); err != nil {
		return netip.AddrPort{}, err
	}
	var req [10]byte
	if _, err := io.ReadFull(c, req[:4]); err != nil {
		return netip.AddrPort{}, err
	}
	reply := []byte{5, 2, 0, 1, 0, 0, 0, 0, 0, 0}
	if bytes.Equal(req[:4], []byte{5, 1, 0, 1}) {
		if _, err := io.ReadFull(c, req[4:]); err != nil {
			return netip.AddrPort{}, err
		}
		addr := netip.AddrFrom4([4]byte(req[4:8]))
		port := binary.BigEndian.Uint16(req[8:])
		for _, prefix := range telegramRanges {
			if prefix.Contains(addr) && port != 0 {
				reply[1] = 0
				_, err := c.Write(reply)
				return netip.AddrPortFrom(addr, port), err
			}
		}
	}
	c.Write(reply)
	return netip.AddrPort{}, errors.New("expected Telegram IPv4 TCP destination")
}

const (
	telegramChat2  = "venus.web.telegram.org"
	telegramMedia2 = "venus-1.web.telegram.org"
	telegramChat4  = "vesta.web.telegram.org"
	telegramMedia4 = "vesta-1.web.telegram.org"
)

// Read only the obfuscated transport marker and signed DC id. The original
// init and all subsequent ciphertext pass through unchanged in both directions.
func telegramHost(init []byte) string {
	if len(init) != 64 {
		return ""
	}
	block, _ := aes.NewCipher(init[8:40])
	var plain [64]byte
	cipher.NewCTR(block, init[40:56]).XORKeyStream(plain[:], init)
	switch binary.LittleEndian.Uint32(plain[56:60]) {
	case 0xefefefef, 0xeeeeeeee, 0xdddddddd:
	default:
		return ""
	}
	// Use Telegram's documented TLS names for each DC. Keep file sessions
	// separate even when they share the same ingress with chat connections.
	// https://core.telegram.org/mtproto/transports#tls-uri-format
	switch int16(binary.LittleEndian.Uint16(plain[60:62])) {
	case 2:
		return telegramChat2
	case -2:
		return telegramMedia2
	case 4:
		return telegramChat4
	case -4:
		return telegramMedia4
	}
	return ""
}

// A losing upgrade must be discarded without a WebSocket/TLS close handshake.
type telegramSocket struct {
	net.Conn
	raw     net.Conn
	writeMu sync.Mutex
	media   bool
}

// relay sends the 64-byte preamble separately. File clients can batch
// many requests in one write. Bound all frames in such a batch, keeping
// the original chat framing, byte order and large uploads intact.
func (s *telegramSocket) Write(p []byte) (int, error) {
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	sent := 0
	for sent < len(p) {
		size := len(p) - sent
		switch {
		case s.media && len(p) > 128 && len(p) <= 32<<10:
			size = min(128, size)
		case sent == 0 && size > 80 && size <= 2048:
			size = min(128, size/2)
		}
		n, err := s.Conn.Write(p[sent : sent+size])
		sent += n
		if err != nil {
			return sent, err
		}
		if n != size {
			return sent, io.ErrShortWrite
		}
	}
	return sent, nil
}

func dialTelegramWS(ctx context.Context, d *net.Dialer, host string, route *telegramFileRoute) (net.Conn, error) {
	// Telegram's WebSocket ingress for DC2/DC4. TLS authenticates the specific DC.
	raw, err := d.DialContext(ctx, "tcp4", "149.154.167.220:443")
	if err != nil {
		return nil, err
	}
	if route != nil {
		file, err := openTelegramFile(ctx, raw, &tls.Config{ServerName: host, MinVersion: tls.VersionTLS12}, route)
		if err != nil {
			return nil, err
		}
		return &telegramSocket{Conn: file, raw: file, media: true}, nil
	}
	return upgradeTelegramWS(ctx, raw, host)
}

func upgradeTelegramWS(ctx context.Context, raw net.Conn, host string) (net.Conn, error) {
	// DialContext no longer owns the socket during the TLS and WS handshakes.
	stop := context.AfterFunc(ctx, func() { raw.Close() })
	deadline, _ := ctx.Deadline()
	raw.SetDeadline(deadline)
	secure := tls.Client(raw, &tls.Config{ServerName: host, MinVersion: tls.VersionTLS12})
	cfg, err := websocket.NewConfig("wss://"+host+"/apiws", "https://web.telegram.org")
	if err != nil {
		stop()
		raw.Close()
		return nil, err
	}
	cfg.Protocol = []string{"binary"}
	ws, err := websocket.NewClient(cfg, secure)
	if !stop() {
		return nil, ctx.Err()
	}
	if err != nil {
		raw.Close()
		return nil, err
	}
	ws.PayloadType = websocket.BinaryFrame
	raw.SetDeadline(time.Time{})
	return &telegramSocket{Conn: ws, raw: raw, media: host == telegramMedia2 || host == telegramMedia4}, nil
}

type telegramDial func(context.Context, string) (net.Conn, error)

// Owned by one listener, with at most four keys (DC2/DC4, chat/media).
type telegramSession struct {
	ws, fallback   telegramDial
	logger         *log.Logger
	mu             sync.Mutex
	stalls         map[string]telegramStall
	recoverFiles   bool
	media2, media4 telegramFileRoute
}

func (s *telegramSession) fileRoute(host string) *telegramFileRoute {
	if !s.recoverFiles || s.fallback == nil {
		return nil
	}
	switch host {
	case telegramMedia2:
		return &s.media2
	case telegramMedia4:
		return &s.media4
	}
	return nil
}

type telegramStall struct {
	until    time.Time
	parallel bool
}

func (s *telegramSession) parallel(host string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	st := s.stalls[host]
	return st.parallel && time.Now().Before(st.until)
}

func (s *telegramSession) websocket(ctx context.Context, host string) net.Conn {
	ctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	conn, err := s.ws(ctx, host)
	if s.fallback == nil || ctx.Err() == context.Canceled {
		// Losing the race is not evidence that the route is down.
		return conn
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	var timeout net.Error
	timedOut := ctx.Err() == context.DeadlineExceeded || errors.As(err, &timeout) && timeout.Timeout()
	if err == nil || !timedOut {
		delete(s.stalls, host)
		return conn
	}
	if s.stalls == nil {
		s.stalls = make(map[string]telegramStall)
	}
	// Two timeouts in a minute enable a single minute of early fallback.
	// More failures don't extend the window indefinitely.
	now := time.Now()
	prev := s.stalls[host]
	recent := now.Before(prev.until)
	if !recent || !prev.parallel {
		s.stalls[host] = telegramStall{until: now.Add(time.Minute), parallel: recent}
	}
	return nil
}

func (s *telegramSession) backup(ctx context.Context, dest string) net.Conn {
	ctx, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	conn, err := s.fallback(ctx, dest)
	if err != nil {
		return nil
	}
	return conn
}

// The private engine log gets only fixed labels and elapsed time. Neither
// endpoint addresses nor dial errors (which may include addresses) are safe.
func (s *telegramSession) logFallback(host string, start, backupAt time.Time, early bool, conn net.Conn, viaBackup bool) {
	if s.logger == nil {
		return
	}
	dc, media := 0, false
	switch host {
	case telegramChat2:
		dc = 2
	case telegramChat4:
		dc = 4
	case telegramMedia2:
		dc, media = 2, true
	case telegramMedia4:
		dc, media = 4, true
	default:
		return
	}
	winner := "ws"
	if conn == nil {
		winner = "none"
	} else if viaBackup {
		winner = "fallback"
	}
	s.logger.Printf("dc=%d media=%t early=%t wait_ms=%d total_ms=%d winner=%s", dc, media, early, backupAt.Sub(start).Milliseconds(), time.Since(start).Milliseconds(), winner)
}

func (s *telegramSession) connect(host, dest string) net.Conn {
	ctx := context.Background()
	if s.fallback == nil {
		if host == "" {
			return nil
		}
		return s.websocket(ctx, host)
	}
	if host == "" {
		return s.backup(ctx, dest)
	}
	start := time.Now()
	serial := func() net.Conn {
		backupAt := time.Now()
		conn := s.backup(ctx, dest)
		s.logFallback(host, start, backupAt, false, conn, true)
		return conn
	}
	if route := s.fileRoute(host); route != nil {
		if reason := route.recovery(); reason != "" {
			if s.logger != nil {
				s.logger.Printf("files=warp reason=%s", reason)
			}
			return route.track(serial())
		}
	}
	if !s.parallel(host) {
		if conn := s.websocket(ctx, host); conn != nil {
			return conn
		}
		return serial()
	}

	// Only the handshakes overlap. Join both dials before giving the relay
	// the one connection allowed to receive the client's initial bytes.
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	type result struct {
		conn   net.Conn
		backup bool
	}
	ready := make(chan result, 2)
	go func() { ready <- result{conn: s.websocket(ctx, host)} }()
	grace := time.NewTimer(time.Second)
	defer grace.Stop()
	select {
	case ws := <-ready:
		if ws.conn != nil {
			return ws.conn
		}
		return serial()
	case <-grace.C:
	}
	backupAt := time.Now()
	go func() { ready <- result{conn: s.backup(ctx, dest), backup: true} }()
	winner := <-ready
	if winner.conn == nil {
		winner = <-ready
	} else {
		cancel()
		if loser := (<-ready).conn; loser != nil {
			if ws, ok := loser.(*telegramSocket); ok {
				ws.raw.Close()
			} else {
				loser.Close()
			}
		}
	}
	s.logFallback(host, start, backupAt, true, winner.conn, winner.backup)
	return winner.conn
}

func (s *telegramSession) relay(c net.Conn) {
	c.SetDeadline(time.Now().Add(5 * time.Second))
	dest, err := telegramDestination(c)
	if err != nil {
		return
	}
	var init [64]byte
	n, err := io.ReadFull(c, init[:])
	if err != nil {
		var timeout net.Error
		if !errors.Is(err, io.ErrUnexpectedEOF) && !(errors.As(err, &timeout) && timeout.Timeout()) {
			return
		}
	}
	c.SetDeadline(time.Time{})
	up := s.connect(telegramHost(init[:n]), dest.String())
	if up == nil {
		return
	}
	defer up.Close()
	up.SetWriteDeadline(time.Now().Add(8 * time.Second))
	if _, err = up.Write(init[:n]); err != nil {
		return
	}
	up.SetWriteDeadline(time.Time{})
	// Close both ends on disconnect, including an idle WebSocket reader.
	done := make(chan struct{})
	go func() {
		defer close(done)
		_, err := io.Copy(up, c)
		// The file monitor wraps the read side. Keep the underlying
		// TCP half-close so the peer can finish its response.
		writer := up
		if tracked, ok := up.(*telegramFileReserveConn); ok {
			writer = tracked.Conn
		}
		if tcp, ok := writer.(*net.TCPConn); ok && err == nil {
			tcp.CloseWrite()
		} else {
			up.SetDeadline(time.Now())
		}
	}()
	io.Copy(c, up)
	c.SetDeadline(time.Now())
	up.SetDeadline(time.Now())
	<-done
}

func runTelegram(iface string, port uint16, fallback string, recoverFiles bool) error {
	dev, err := net.InterfaceByName(iface)
	if err != nil {
		return err
	}
	d := physicalDialer(dev.Index)
	var back telegramDial
	switch fallback {
	case "direct":
		back = func(ctx context.Context, dest string) (net.Conn, error) { return d.DialContext(ctx, "tcp4", dest) }
	case "block":
		// No fallback is allowed. Only attempt the WebSocket.
	default:
		p, err := strconv.ParseUint(fallback, 10, 16)
		if err != nil || p == 0 {
			return errors.New("invalid Telegram fallback")
		}
		socks, err := proxy.SOCKS5("tcp4", loopback(uint16(p)), nil, &net.Dialer{})
		if err != nil {
			return err
		}
		back = func(ctx context.Context, dest string) (net.Conn, error) {
			return socks.(proxy.ContextDialer).DialContext(ctx, "tcp", dest)
		}
	}
	listener, err := net.Listen("tcp4", loopback(port))
	if err != nil {
		return err
	}
	defer listener.Close()
	fmt.Fprintln(os.Stderr, "V2DPI Telegram ready", listener.Addr())
	session := &telegramSession{
		recoverFiles: recoverFiles && fallback != "direct" && fallback != "block",
		fallback:     back,
		logger:       log.New(os.Stderr, "V2DPI Telegram ", log.LstdFlags),
	}
	session.ws = func(ctx context.Context, host string) (net.Conn, error) {
		return dialTelegramWS(ctx, d, host, session.fileRoute(host))
	}
	return serveLocal(listener, session.relay)
}
