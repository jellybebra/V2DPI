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
	"net"
	"net/netip"
	"os"
	"strconv"
	"time"

	"golang.org/x/net/proxy"
	"golang.org/x/net/websocket"
)

var telegramRanges = []netip.Prefix{
	netip.MustParsePrefix("91.108.56.0/22"), netip.MustParsePrefix("91.108.4.0/22"),
	netip.MustParsePrefix("91.108.8.0/22"), netip.MustParsePrefix("91.108.16.0/22"),
	netip.MustParsePrefix("91.108.12.0/22"), netip.MustParsePrefix("149.154.160.0/20"),
	netip.MustParsePrefix("91.105.192.0/23"), netip.MustParsePrefix("91.108.20.0/22"),
	netip.MustParsePrefix("185.76.151.0/24"),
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
	dc := int(int16(binary.LittleEndian.Uint16(plain[60:62])))
	suffix := ""
	if dc < 0 {
		dc = -dc
		suffix = "-1"
	}
	if dc != 2 && dc != 4 {
		return ""
	}
	return fmt.Sprintf("kws%d%s.web.telegram.org", dc, suffix)
}

func dialTelegramWS(ctx context.Context, d *net.Dialer, host string) (net.Conn, error) {
	// Telegram's WebSocket ingress for DC2/DC4. TLS authenticates the specific DC.
	raw, err := d.DialContext(ctx, "tcp4", "149.154.167.220:443")
	if err != nil {
		return nil, err
	}
	deadline, _ := ctx.Deadline()
	raw.SetDeadline(deadline)
	secure := tls.Client(raw, &tls.Config{ServerName: host, MinVersion: tls.VersionTLS12})
	cfg, err := websocket.NewConfig("wss://"+host+"/apiws", "https://web.telegram.org")
	if err != nil {
		raw.Close()
		return nil, err
	}
	cfg.Protocol = []string{"binary"}
	ws, err := websocket.NewClient(cfg, secure)
	if err != nil {
		raw.Close()
		return nil, err
	}
	ws.PayloadType = websocket.BinaryFrame
	raw.SetDeadline(time.Time{})
	return ws, nil
}

type telegramDial func(context.Context, string) (net.Conn, error)

func telegramRelay(c net.Conn, wsDial, fallback telegramDial) {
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
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	var up net.Conn
	if host := telegramHost(init[:n]); host != "" {
		up, err = wsDial(ctx, host)
	}
	cancel()
	if up == nil {
		ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
		up, err = fallback(ctx, dest.String())
		cancel()
		if err != nil {
			return
		}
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
		if tcp, ok := up.(*net.TCPConn); ok && err == nil {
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

func runTelegram(iface string, port uint16, fallback string) error {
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
		back = func(context.Context, string) (net.Conn, error) { return nil, errors.New("fallback unavailable") }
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
	return serveLocal(listener, func(c net.Conn) {
		telegramRelay(c, func(ctx context.Context, host string) (net.Conn, error) { return dialTelegramWS(ctx, d, host) }, back)
	})
}
