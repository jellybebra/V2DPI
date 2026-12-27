package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/tls"
	"crypto/x509"
	"errors"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"testing"
	"testing/synctest"
	"time"

	"github.com/gorilla/websocket"
)

// A real WebSocket pair on a net.Pipe lets synctest advance the clock
// while either side waits for a new frame or the rest of a partial one.
type fileUpgrade struct {
	*httptest.ResponseRecorder
	conn net.Conn
	buf  *bufio.ReadWriter
}

func (u fileUpgrade) Hijack() (net.Conn, *bufio.ReadWriter, error) {
	return u.conn, u.buf, nil
}

func filePair(t *testing.T, route *telegramFileRoute) (*telegramFileSocket, *websocket.Conn) {
	t.Helper()
	raw, peer := net.Pipe()
	t.Cleanup(func() { raw.Close(); peer.Close() })
	ready := make(chan *websocket.Conn, 1)
	go func() {
		buf := bufio.NewReadWriter(bufio.NewReader(peer), bufio.NewWriter(peer))
		req, err := http.ReadRequest(buf.Reader)
		if err != nil {
			t.Error(err)
			peer.Close()
			return
		}
		u := websocket.Upgrader{}
		c, err := u.Upgrade(fileUpgrade{httptest.NewRecorder(), peer, buf}, req, nil)
		if err != nil {
			t.Error(err)
			peer.Close()
			return
		}
		ready <- c
	}()
	d := websocket.Dialer{NetDialContext: func(context.Context, string, string) (net.Conn, error) { return raw, nil }}
	ws, _, err := d.DialContext(t.Context(), "ws://example.test/apiws", nil)
	if err != nil {
		t.Fatal(err)
	}
	c := &telegramFileSocket{Conn: raw, ws: ws, route: route}
	t.Cleanup(func() { c.Close() })
	return c, <-ready
}

func fileSend(t *testing.T, c net.Conn, server *websocket.Conn, size int) {
	t.Helper()
	p := bytes.Repeat([]byte{0x61}, size)
	done := make(chan error, 1)
	go func() { _, err := c.Write(p); done <- err }()
	kind, b, err := server.ReadMessage()
	if err != nil || kind != websocket.BinaryMessage || !bytes.Equal(b, p) {
		t.Fatal("write changed", len(b), err)
	}
	if err = <-done; err != nil {
		t.Fatal(err)
	}
}

func fileReply(t *testing.T, c net.Conn, server *websocket.Conn, size int) {
	t.Helper()
	p := bytes.Repeat([]byte{0xaa}, size)
	done := make(chan error, 1)
	go func() { done <- server.WriteMessage(websocket.BinaryMessage, p) }()
	b := make([]byte, size)
	if _, err := io.ReadFull(c, b); err != nil || !bytes.Equal(b, p) {
		t.Fatal("read changed", err)
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}

func TestTelegramFileFirstRequest(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := new(telegramFileRoute)
		c, peer := filePair(t, r)
		fileSend(t, c, peer, 64)
		time.Sleep(time.Minute)
		fileSend(t, c, peer, 80)
		fileReply(t, c, peer, 5)
		time.Sleep(telegramFileReplyWait - time.Millisecond)
		fileSend(t, c, peer, 128)
		if r.recovery() != "" {
			t.Fatal("shortened deadline")
		}
		start := time.Now()
		if _, err := c.Read(make([]byte, 1)); err == nil || time.Since(start) != time.Millisecond || r.recovery() != "media_silent" {
			t.Fatal(err, time.Since(start), r.recovery())
		}
		time.Sleep(telegramFileReserve - time.Second)
		r.observe("media_stalled")
		if r.recovery() != "media_silent" {
			t.Fatal("another connection changed the active reason")
		}
		time.Sleep(time.Second)
		if r.recovery() != "" {
			t.Fatal("recovery window was extended")
		}
	})
}

func TestTelegramFileProgressAndIdle(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := new(telegramFileRoute)
		c, peer := filePair(t, r)
		fileSend(t, c, peer, 123)
		fileReply(t, c, peer, 90)
		time.Sleep(time.Minute)
		fileReply(t, c, peer, 4000)
		// Stop the consumer mid-message. Even a long local pause must be safe.
		done := make(chan error, 1)
		go func() { done <- peer.WriteMessage(websocket.BinaryMessage, make([]byte, 5000)) }()
		if _, err := io.ReadFull(c, make([]byte, 100)); err != nil {
			t.Fatal(err)
		}
		time.Sleep(time.Minute)
		if _, err := io.ReadFull(c, make([]byte, 4900)); err != nil {
			t.Fatal(err)
		}
		if err := <-done; err != nil {
			t.Fatal(err)
		}
		// Leave a read blocked between frames with no file outstanding.
		go func() { time.Sleep(time.Minute); _ = peer.WriteMessage(websocket.BinaryMessage, []byte{9}) }()
		if _, err := io.ReadFull(c, make([]byte, 1)); err != nil {
			t.Fatal(err)
		}
		c.Close()
		if r.recovery() != "" {
			t.Fatal("idle socket selected fallback")
		}
	})
}

func TestTelegramFilePartialResponse(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := new(telegramFileRoute)
		c, peer := filePair(t, r)
		fileSend(t, c, peer, 172)
		go func() {
			out, err := peer.NextWriter(websocket.BinaryMessage)
			if err != nil {
				t.Error(err)
				return
			}
			// A continuation is required. Leave the message unfinished.
			for range 3 {
				if _, err = out.Write(make([]byte, 16384)); err != nil {
					t.Error(err)
					return
				}
				time.Sleep(2 * time.Second)
			}
		}()
		if _, err := io.ReadFull(c, make([]byte, 3*16384)); err != nil {
			t.Fatal(err)
		}
		start := time.Now()
		if _, err := c.Read(make([]byte, 1)); err == nil || time.Since(start) != telegramFileReplyWait || r.recovery() != "media_stalled" {
			t.Fatal(err, time.Since(start), r.recovery())
		}
	})
}

func TestTelegramFileOnlyConsecutiveRemoteCloses(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := new(telegramFileRoute)
		early := func() {
			c, peer := filePair(t, r)
			fileSend(t, c, peer, 140)
			fileReply(t, c, peer, 5)
			peer.Close()
			if _, err := c.Read(make([]byte, 1)); err == nil {
				t.Fatal("expected EOF")
			}
			c.Close()
		}
		early()
		time.Sleep(telegramFileRetry)
		early()
		c, peer := filePair(t, r)
		fileSend(t, c, peer, 87)
		fileReply(t, c, peer, 96)
		c.Close()
		early()
		c, peer = filePair(t, r)
		fileSend(t, c, peer, 178)
		c.Close()
		_, _ = c.Read(make([]byte, 1))
		time.Sleep(telegramFileReplyWait)
		if r.recovery() != "" {
			t.Fatal("local close, isolated failure or stale timer selected a route")
		}
		early()
		if r.recovery() != "media_closed" {
			t.Fatal("missed repeated remote closes")
		}
	})
}

func TestTelegramFileAuthenticatedUpgrade(t *testing.T) {
	s := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		u := websocket.Upgrader{Subprotocols: []string{"binary"}, CheckOrigin: func(r *http.Request) bool {
			return r.TLS.ServerName == "example.com" && r.URL.Path == "/apiws" && r.Header.Get("Origin") == "https://web.telegram.org"
		}}
		ws, err := u.Upgrade(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		defer ws.Close()
		if ws.Subprotocol() != "binary" {
			t.Error("wrong protocol")
			return
		}
		for {
			k, p, err := ws.ReadMessage()
			if err != nil {
				return
			}
			if err = ws.WriteMessage(k, p); err != nil {
				return
			}
		}
	}))
	defer s.Close()
	roots := x509.NewCertPool()
	roots.AddCert(s.Certificate())
	for _, name := range []string{"wrong.example.org", "example.com"} {
		raw, err := net.DialTimeout("tcp", s.Listener.Addr().String(), time.Second)
		if err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithTimeout(t.Context(), 3*time.Second)
		c, err := openTelegramFile(ctx, raw, &tls.Config{ServerName: name, RootCAs: roots, MinVersion: tls.VersionTLS12}, new(telegramFileRoute))
		cancel()
		if name != "example.com" {
			var bad *tls.CertificateVerificationError
			if !errors.As(err, &bad) {
				t.Fatalf("certificate validation %v", err)
			}
			continue
		}
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		if err = c.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
			t.Fatal(err)
		}
		for _, size := range []int{64, 128, 10000, 128 * 1024, 23} {
			p := bytes.Repeat([]byte{0x36}, size)
			if n, err := c.Write(p); err != nil || n != size {
				t.Fatal("write", n, err)
			}
			b := make([]byte, size)
			if _, err := io.ReadFull(c, b); err != nil || !bytes.Equal(b, p) {
				t.Fatal("echo", err)
			}
		}
	}
}

func TestTelegramFileUnansweredBatch(t *testing.T) {
	for _, reading := range []bool{false, true} {
		synctest.Test(t, func(t *testing.T) {
			r := new(telegramFileRoute)
			c, peer := filePair(t, r)
			fileSend(t, c, peer, 128)
			fileReply(t, c, peer, 160)
			done := make(chan error, 1)
			begin := func() {
				go func() { _, err := c.Read(make([]byte, 128)); done <- err }()
				synctest.Wait()
			}
			if reading {
				begin()
			}
			for range telegramFileBatchMin / 128 {
				fileSend(t, c, peer, 128)
			}
			if !reading {
				time.Sleep(time.Minute)
				if r.recovery() != "" {
					t.Fatal("no active reader")
				}
				begin()
			}
			start := time.Now()
			time.Sleep(time.Second)
			fileSend(t, c, peer, 128)
			if err := <-done; err == nil || r.recovery() != "media_stalled" || time.Since(start) != telegramFileReplyWait {
				t.Fatal(err, r.recovery(), time.Since(start))
			}
		})
	}
}

func TestTelegramFileSmallWritesAndUpload(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		r := new(telegramFileRoute)
		c, peer := filePair(t, r)
		fileSend(t, c, peer, 90)
		fileReply(t, c, peer, 101)
		for _, size := range []int{telegramFileBatchMin - 1, telegramFileBatchMax + 1, telegramFileBatchMin} {
			done := make(chan error, 1)
			go func() { _, err := c.Read(make([]byte, 100)); done <- err }()
			synctest.Wait()
			fileSend(t, c, peer, size)
			if size == telegramFileBatchMin {
				time.Sleep(telegramFileReplyWait - time.Millisecond)
			} else {
				time.Sleep(time.Minute)
			}
			if err := peer.WriteMessage(websocket.BinaryMessage, []byte{9}); err != nil {
				t.Fatal(err)
			}
			if err := <-done; err != nil {
				t.Fatal(err)
			}
			time.Sleep(telegramFileReplyWait)
			if r.recovery() != "" {
				t.Fatal(size, "false recovery")
			}
		}
	})
}
