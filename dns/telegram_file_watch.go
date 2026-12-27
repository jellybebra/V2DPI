package main

import (
	"context"
	"crypto/tls"
	"io"
	"net"
	"net/http"
	"sync"
	"time"

	"github.com/gorilla/websocket"
)

const (
	telegramFileReplyWait = 3 * time.Second
	telegramFileReserve   = 30 * time.Second
	telegramFileRetry     = 10 * time.Second
	telegramFileBatchMin  = 1 << 10
	telegramFileBatchMax  = 32 << 10
)

// Scoped to one file DC in one running session. Neither peer addresses
// nor request data are stored. Concurrent failures cannot extend a detour.
type telegramFileRoute struct {
	mu                sync.Mutex
	until, retryUntil time.Time
	reason            string
}

func (r *telegramFileRoute) recovery() string {
	r.mu.Lock()
	defer r.mu.Unlock()
	if time.Now().Before(r.until) {
		return r.reason
	}
	return ""
}

func (r *telegramFileRoute) observe(reason string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	now := time.Now()
	if now.Before(r.until) {
		return
	}
	// A single early disconnect can recover on Telegram's own retry.
	if reason == "media_closed" && !now.Before(r.retryUntil) {
		r.retryUntil = now.Add(telegramFileRetry)
		return
	}
	r.retryUntil = time.Time{}
	if reason != "" {
		r.until = now.Add(telegramFileReserve)
		r.reason = reason
	}
}

// NextReader distinguishes a slow/incomplete WebSocket message from an
// idle connection between messages. Stream directly into the caller's
// buffer. Never buffer a whole file, inspect MTProto, or replay a write.
type telegramFileSocket struct {
	net.Conn
	ws               *websocket.Conn
	route            *telegramFileRoute
	readMu           sync.Mutex
	message          io.Reader
	writeMu          sync.Mutex
	mu               sync.Mutex
	writeDeadline    time.Time
	sent, received   int
	closed, next     bool
	unanswered       int
	waiting, payload time.Time
	timer            *time.Timer
}

func openTelegramFile(ctx context.Context, raw net.Conn, tc *tls.Config, route *telegramFileRoute) (net.Conn, error) {
	stop := context.AfterFunc(ctx, func() { raw.Close() })
	d := websocket.Dialer{
		NetDialContext:  func(context.Context, string, string) (net.Conn, error) { return raw, nil },
		TLSClientConfig: tc,
		Subprotocols:    []string{"binary"},
	}
	ws, _, err := d.DialContext(ctx, "wss://"+tc.ServerName+"/apiws", http.Header{"Origin": {"https://web.telegram.org"}})
	if !stop() {
		return nil, ctx.Err()
	}
	if err != nil {
		raw.Close()
		return nil, err
	}
	return &telegramFileSocket{Conn: raw, ws: ws, route: route}, nil
}

// Share a single lazy timer across all reads. Only time spent waiting
// inside Read counts, never time the client takes to consume a chunk.
func (w *telegramFileSocket) armLocked() {
	if !w.closed && w.timer == nil {
		w.timer = time.AfterFunc(telegramFileReplyWait, w.check)
	}
}

func (w *telegramFileSocket) check() {
	w.mu.Lock()
	w.timer = nil
	if w.closed {
		w.mu.Unlock()
		return
	}
	deadline, reason := w.waiting, "media_silent"
	if deadline.IsZero() {
		deadline, reason = w.payload, "media_stalled"
	}
	if deadline.IsZero() {
		w.mu.Unlock()
		return
	}
	if delay := time.Until(deadline); delay > 0 {
		w.timer = time.AfterFunc(delay, w.check)
		w.mu.Unlock()
		return
	}
	w.finishLocked(reason)
	w.mu.Unlock()
	_ = w.Conn.Close()
}

func (w *telegramFileSocket) finishLocked(reason string) {
	if w.closed {
		return
	}
	w.closed = true
	if w.timer != nil {
		w.timer.Stop()
		w.timer = nil
	}
	if reason != "" {
		w.route.observe(reason)
	}
}

// A connection can also freeze between complete messages. Look for an
// unanswered batch while the client is actively reading. Tiny control
// writes, a long pause after an answer and bulk uploads are not evidence.
func (w *telegramFileSocket) batchLocked() {
	if w.unanswered > telegramFileBatchMax {
		w.payload = time.Time{}
	} else if w.unanswered >= telegramFileBatchMin && w.payload.IsZero() {
		w.payload = time.Now().Add(telegramFileReplyWait)
		w.armLocked()
	}
}

func (w *telegramFileSocket) Read(p []byte) (int, error) {
	w.readMu.Lock()
	defer w.readMu.Unlock()
	for {
		if w.message == nil {
			w.mu.Lock()
			if w.closed {
				w.mu.Unlock()
				return 0, net.ErrClosed
			}
			w.next = true
			w.batchLocked()
			w.mu.Unlock()
			_, message, err := w.ws.NextReader()
			if err != nil {
				w.readResult(0, err)
				return 0, err
			}
			w.message = message
		}
		w.mu.Lock()
		w.next = false
		w.payload = time.Now().Add(telegramFileReplyWait)
		w.armLocked()
		w.mu.Unlock()
		n, err := w.message.Read(p)
		if err == io.EOF {
			w.message = nil
			err = nil
		}
		w.readResult(n, err)
		if n != 0 || err != nil || len(p) == 0 {
			return n, err
		}
	}
}

func (w *telegramFileSocket) readResult(n int, err error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.next = false
	w.payload = time.Time{}
	if n > 0 {
		w.unanswered = 0
	}
	if w.closed {
		return
	}
	if w.received < 64 {
		w.received += n
		if w.received >= 64 {
			w.waiting = time.Time{}
			w.route.observe("")
		}
	}
	if err != nil {
		reason := ""
		if !w.waiting.IsZero() {
			reason = "media_closed"
		}
		w.finishLocked(reason)
	}
}

func (w *telegramFileSocket) Write(p []byte) (int, error) {
	w.writeMu.Lock()
	defer w.writeMu.Unlock()
	w.mu.Lock()
	deadline := w.writeDeadline
	w.mu.Unlock()
	_ = w.ws.SetWriteDeadline(deadline)
	err := w.ws.WriteMessage(websocket.BinaryMessage, p)
	w.mu.Lock()
	defer w.mu.Unlock()
	if err != nil {
		w.finishLocked("")
		return 0, err
	}
	// A 64-byte preamble alone is not a request. Further writes
	// cannot postpone the first reply deadline.
	if !w.closed && w.received >= 64 {
		w.unanswered = min(w.unanswered+len(p), telegramFileBatchMax+1)
		if w.next {
			w.batchLocked()
		}
	} else if !w.closed && w.sent <= 64 {
		w.sent += len(p)
		if w.sent > 64 {
			w.waiting = time.Now().Add(telegramFileReplyWait)
			w.armLocked()
		}
	}
	return len(p), nil
}

func (w *telegramFileSocket) SetWriteDeadline(t time.Time) error {
	w.mu.Lock()
	w.writeDeadline = t
	w.mu.Unlock()
	return w.Conn.SetWriteDeadline(t)
}

func (w *telegramFileSocket) SetDeadline(t time.Time) error {
	if err := w.SetWriteDeadline(t); err != nil {
		return err
	}
	return w.SetReadDeadline(t)
}

func (w *telegramFileSocket) Close() error {
	w.mu.Lock()
	w.finishLocked("")
	w.mu.Unlock()
	return w.Conn.Close()
}
