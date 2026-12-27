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
	telegramFileAffinity  = time.Minute
	telegramFileRetry     = 10 * time.Second
	telegramFileBatchMin  = 1 << 10
	telegramFileBatchMax  = 32 << 10
	telegramFileProgress  = 2 << 10
	telegramGridRequest   = 8 << 10
	telegramGridReplies   = 16
	telegramGridSmall     = 384
)

// Scoped to one file DC in one running session. Neither peer addresses
// nor request data are stored. Concurrent failures cannot extend a detour.
type telegramFileRoute struct {
	mu                sync.Mutex
	until, retryUntil time.Time
	shortUntil        time.Time
	activeUntil       time.Time
	reason            string
}

func (r *telegramFileRoute) recovery() string {
	r.mu.Lock()
	defer r.mu.Unlock()
	now := time.Now()
	if now.Before(r.until) {
		return r.reason
	}
	if now.Before(r.activeUntil) {
		return "media_active"
	}
	return ""
}

// Do not alternate exits in the middle of a working file transfer. Only a
// substantial read on a selected WARP file connection can renew that DC.
// Idle sockets, small replies and sockets from a past recovery cannot.
type telegramFileReserveConn struct {
	net.Conn
	route  *telegramFileRoute
	window time.Time
}

func (r *telegramFileRoute) track(c net.Conn) net.Conn {
	if c == nil {
		return nil
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	return &telegramFileReserveConn{Conn: c, route: r, window: r.until}
}

func (c *telegramFileReserveConn) Read(p []byte) (int, error) {
	n, err := c.Conn.Read(p)
	if n >= telegramFileProgress {
		r := c.route
		r.mu.Lock()
		now := time.Now()
		if c.window == r.until && (now.Before(r.until) || now.Before(r.activeUntil)) {
			r.activeUntil = now.Add(telegramFileAffinity)
		}
		r.mu.Unlock()
	}
	return n, err
}

func (r *telegramFileRoute) observe(reason string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	now := time.Now()
	if now.Before(r.until) || now.Before(r.activeUntil) {
		return
	}
	// A short answer clears a pending early EOF, but by itself does not
	// prove that a batch of thumbnails made progress.
	switch reason {
	case "":
		r.retryUntil = time.Time{}
		return
	case "progress":
		r.shortUntil = time.Time{}
		return
	case "media_closed", "media_retries":
		window := &r.retryUntil
		if reason == "media_retries" {
			window = &r.shortUntil
		}
		if !now.Before(*window) {
			*window = now.Add(telegramFileRetry)
			return
		}
	}
	r.retryUntil = time.Time{}
	r.shortUntil = time.Time{}
	r.until = now.Add(telegramFileReserve)
	r.reason = reason
}

// A fast scroll can produce a large batch with many small replies and no
// subsequent file data. Measure complete WebSocket messages, never the size
// of the caller's read buffer. Discard old, sparse or upload-sized batches.
type telegramGridBatch struct {
	start                       time.Time
	sent, replies, messageBytes int
}

func (b *telegramGridBatch) write(n int) {
	if b.start.IsZero() || time.Since(b.start) > telegramFileReplyWait {
		b.start, b.sent, b.replies = time.Now(), 0, 0
	}
	b.sent = min(telegramFileBatchMax+1, b.sent+n)
}

func (b *telegramGridBatch) read(n int, complete bool) {
	b.messageBytes = min(telegramGridSmall+1, b.messageBytes+n)
	// Gorilla may return EOF on a separate read after the next request
	// has already been sent. Reset on the actual payload, never on that EOF.
	if n > 0 && b.messageBytes > telegramGridSmall {
		b.start, b.sent, b.replies = time.Time{}, 0, 0
	}
	if !complete {
		return
	}
	if b.messageBytes > 0 && b.messageBytes <= telegramGridSmall && b.sent > 0 {
		b.replies = min(telegramGridReplies, b.replies+1)
	}
	b.messageBytes = 0
}

func (b *telegramGridBatch) pending() bool {
	return b.sent >= telegramGridRequest && b.sent <= telegramFileBatchMax &&
		b.replies >= telegramGridReplies && time.Since(b.start) <= telegramFileReplyWait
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
	requested        time.Time
	closed, next     bool
	unanswered       int
	grid             telegramGridBatch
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
		if w.next && w.unanswered < telegramFileBatchMin {
			reason = "media_short_replies"
		}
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
	// Telegram can abandon a file socket after several small replies and
	// retry immediately. Count only short, unfinished batches. A single
	// cancelled scroll, a completed exchange or an upload is insufficient.
	if reason == "" && w.unanswered > 0 && w.received >= 64 && w.received < telegramFileProgress &&
		w.sent >= telegramFileBatchMin && w.sent <= telegramFileBatchMax &&
		!w.requested.IsZero() && time.Since(w.requested) <= telegramFileReplyWait {
		reason = "media_retries"
	}
	if reason != "" {
		w.route.observe(reason)
	}
}

// A connection can also freeze between complete messages. Look for an
// unanswered batch while the client is actively reading. Tiny control
// writes, a long pause after an answer and bulk uploads are not evidence.
func (w *telegramFileSocket) batchLocked() {
	if w.unanswered > telegramFileBatchMax || (w.unanswered < telegramFileBatchMin && !w.grid.pending()) {
		w.payload = time.Time{}
	} else if w.payload.IsZero() {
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
	w.grid.read(n, w.message == nil && err == nil)
	if n > 0 {
		w.unanswered = 0
	}
	if w.closed {
		return
	}
	if w.received < telegramFileProgress {
		before := w.received
		w.received += n
		if before < 64 && w.received >= 64 {
			w.waiting = time.Time{}
			w.route.observe("")
		}
		if w.received >= telegramFileProgress {
			w.route.observe("progress")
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
	if w.closed {
		return len(p), nil
	}
	if w.received < telegramFileProgress {
		w.sent = min(w.sent+len(p), telegramFileBatchMax+1)
	}
	if w.received >= 64 {
		w.grid.write(len(p))
		w.unanswered = min(w.unanswered+len(p), telegramFileBatchMax+1)
		if w.next {
			w.batchLocked()
		}
	} else if w.sent > 64 && w.requested.IsZero() {
		w.requested = time.Now()
		w.waiting = w.requested.Add(telegramFileReplyWait)
		w.armLocked()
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
