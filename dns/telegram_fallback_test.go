package main

import (
	"bytes"
	"context"
	"errors"
	"io"
	"log"
	"net"
	"os"
	"sync"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
)

const chatDC = "venus.web.telegram.org"
const testDestination = "192.0.2.1:443"

func waitDeadline(ctx context.Context, _ string) (net.Conn, error) {
	<-ctx.Done()
	return nil, ctx.Err()
}

func TestTelegramFallbackWindow(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		var backups int
		s := &telegramSession{ws: waitDeadline, fallback: func(ctx context.Context, dest string) (net.Conn, error) {
			if dest != testDestination {
				t.Errorf("different destination: %s", dest)
			}
			backups++
			time.Sleep(80 * time.Millisecond)
			a, b := net.Pipe()
			b.Close()
			return a, nil
		}}
		check := func(host string, want time.Duration) {
			t.Helper()
			start := time.Now()
			c := s.connect(host, testDestination)
			if c == nil {
				t.Fatal("missing connection")
			}
			c.Close()
			if elapsed := time.Since(start); elapsed != want {
				t.Fatalf("%s: %v, want %v", host, elapsed, want)
			}
		}
		check(chatDC, 4080*time.Millisecond)
		if s.parallel(chatDC) {
			t.Fatal("one timeout triggered fallback")
		}
		time.Sleep(time.Minute)
		check(chatDC, 4080*time.Millisecond)
		if s.parallel(chatDC) {
			t.Fatal("stale timeout counted")
		}
		check(chatDC, 4080*time.Millisecond)
		if !s.parallel(chatDC) {
			t.Fatal("two consecutive timeouts did not arm")
		}
		if s.parallel("venus-1.web.telegram.org") || s.parallel("vesta.web.telegram.org") || (&telegramSession{}).parallel(chatDC) {
			t.Fatal("shared across media, DC or session")
		}
		check(chatDC, 1080*time.Millisecond)
		if !s.parallel(chatDC) {
			t.Fatal("cancelled dial erased evidence")
		}
		check("", 80*time.Millisecond)
		time.Sleep(time.Minute - 1240*time.Millisecond)
		if s.parallel(chatDC) {
			t.Fatal("fallback window extended")
		}
		check(chatDC, 4080*time.Millisecond)
		if backups != 6 {
			t.Fatal("wrong number of backups", backups)
		}
	})
}

func TestTelegramParallelFallback(t *testing.T) {
	for _, tc := range []struct {
		name             string
		cold             bool
		ws, fallback     time.Duration
		want             time.Duration
		useBackup, armed bool
	}{
		// Zero delays simulate a stall. A negative duration means immediate refusal.
		{"healthy without prior stalls", true, 1500, 80, 1500, false, false},
		{"fast WS clears stalls", false, 80, 80, 80, false, false},
		{"immediate refusal", false, -1, 80, 80, true, false},
		{"unavailable fallback keeps WS", false, 1800, -1, 1800, true, false},
		{"slow fallback cancelled", false, 1270, 0, 1270, true, false},
		{"slow WS cancelled", false, 0, 140, 1140, true, true},
		{"neither connects", false, 0, 0, 9000, true, true},
		{"disabled fallback", false, 0, -1, 4000, true, true},
		{"no history", true, 0, 0, 12000, true, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				var calls, active atomic.Int32
				dial := func(ms time.Duration, backup bool) telegramDial {
					return func(ctx context.Context, _ string) (net.Conn, error) {
						active.Add(1)
						defer active.Add(-1)
						if backup {
							calls.Add(1)
						}
						if ms < 0 {
							return nil, errors.New("refused")
						}
						if ms == 0 {
							return waitDeadline(ctx, "")
						}
						select {
						case <-ctx.Done():
							return nil, ctx.Err()
						case <-time.After(ms * time.Millisecond):
							a, b := net.Pipe()
							b.Close()
							return a, nil
						}
					}
				}
				s := &telegramSession{ws: dial(tc.ws, false), fallback: dial(tc.fallback, true)}
				if !tc.cold {
					s.stalls = map[string]telegramStall{chatDC: {until: time.Now().Add(time.Minute), parallel: true}}
				}
				start := time.Now()
				c := s.connect(chatDC, testDestination)
				if elapsed := time.Since(start); elapsed != tc.want*time.Millisecond {
					t.Fatalf("elapsed %v", elapsed)
				}
				if got := calls.Load(); got > 1 || (got == 1) != tc.useBackup {
					t.Fatalf("backup calls %d", got)
				}
				if active.Load() != 0 {
					t.Fatal("unjoined dial")
				}
				if s.parallel(chatDC) != tc.armed {
					t.Fatal("unexpected fallback state")
				}
				if (c != nil) != (tc.ws > 0 || tc.useBackup && tc.fallback > 0) {
					t.Fatal("unexpected connection outcome")
				}
				if c != nil {
					c.Close()
				}
			})
		})
	}
}

func TestTelegramUpgradeCancellation(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		raw, peer := net.Pipe()
		defer peer.Close()
		ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		defer cancel()
		done := make(chan error, 1)
		go func() { _, err := upgradeTelegramWS(ctx, raw, chatDC); done <- err }()
		synctest.Wait()
		start := time.Now()
		cancel()
		if err := <-done; !errors.Is(err, context.Canceled) {
			t.Fatalf("upgrade error: %v", err)
		}
		if time.Since(start) != 0 {
			t.Fatal("waited for handshake timeout after cancel")
		}
		if _, err := peer.Read(make([]byte, 1)); err != io.EOF {
			t.Fatalf("socket not closed: %v", err)
		}
	})
}

func TestTelegramDiscardLateWinner(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		backup, peer := net.Pipe()
		defer peer.Close()
		primary, other := net.Pipe()
		defer other.Close()
		s := &telegramSession{
			stalls: map[string]telegramStall{chatDC: {until: time.Now().Add(time.Minute), parallel: true}},
			ws: func(ctx context.Context, _ string) (net.Conn, error) {
				<-ctx.Done()
				// Simulate a successful upgrade racing cancellation. A graceful
				// WS close would block, so only the raw socket may be used.
				return &telegramSocket{raw: primary}, nil
			},
			fallback: func(context.Context, string) (net.Conn, error) { return backup, nil },
		}
		c, local := net.Pipe()
		defer c.Close()
		go func() { defer local.Close(); s.relay(local) }()
		handshake := func(req []byte, size int) {
			t.Helper()
			if _, err := c.Write(req); err != nil {
				t.Fatal(err)
			}
			if _, err := io.ReadFull(c, make([]byte, size)); err != nil {
				t.Fatal(err)
			}
		}
		handshake([]byte{5, 1, 0}, 2)
		handshake([]byte{5, 1, 0, 1, 149, 154, 167, 50, 1, 187}, 10)
		payload := append(desktopInit(2), []byte("only once")...)
		go func() {
			if _, err := c.Write(payload); err != nil {
				t.Error(err)
			}
		}()
		got := make([]byte, len(payload))
		peer.SetReadDeadline(time.Now().Add(2 * time.Second))
		if _, err := io.ReadFull(peer, got); err != nil || !bytes.Equal(got, payload) {
			t.Fatalf("invalid backup payload %x, err %v", got, err)
		}
		peer.SetReadDeadline(time.Now().Add(time.Millisecond))
		if _, err := peer.Read(make([]byte, 1)); !errors.Is(err, os.ErrDeadlineExceeded) {
			t.Fatalf("unexpected extra bytes or disconnect: %v", err)
		}
		if _, err := other.Read(make([]byte, 1)); err != io.EOF {
			t.Fatal("losing WS left open or received data", err)
		}
	})
}

func TestTelegramConcurrentDials(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		s := &telegramSession{ws: waitDeadline, fallback: waitDeadline}
		for i := 0; i < 2; i++ {
			var wg sync.WaitGroup
			for j := 0; j < 20; j++ {
				wg.Go(func() {
					if c := s.connect(chatDC, testDestination); c != nil {
						t.Error("unexpected success")
						c.Close()
					}
				})
			}
			wg.Wait()
			if !s.parallel(chatDC) {
				t.Fatal("missing shared evidence")
			}
		}
	})
}

func TestTelegramFallbackLog(t *testing.T) {
	for _, tc := range []struct {
		name, host string
		early      bool
		ws, back   time.Duration
		want       string
	}{
		{"healthy", chatDC, false, 80, 0, ""},
		{"unsupported", "", false, 0, 80, ""},
		{"unknown name", "not-a-dc.invalid", true, 0, 80, ""},
		{"regular", chatDC, false, 0, 80, "dc=2 media=false early=false wait_ms=4000 total_ms=4080 winner=fallback\n"},
		{"media", "vesta-1.web.telegram.org", true, 0, 80, "dc=4 media=true early=true wait_ms=1000 total_ms=1080 winner=fallback\n"},
		{"primary won", "venus-1.web.telegram.org", true, 1120, 0, "dc=2 media=true early=true wait_ms=1000 total_ms=1120 winner=ws\n"},
		{"both failed", "vesta.web.telegram.org", true, 0, 0, "dc=4 media=false early=true wait_ms=1000 total_ms=9000 winner=none\n"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				var out bytes.Buffer
				dial := func(ms time.Duration) telegramDial {
					return func(ctx context.Context, _ string) (net.Conn, error) {
						if ms == 0 {
							<-ctx.Done()
							return nil, errors.New("private upstream address")
						}
						time.Sleep(ms * time.Millisecond)
						a, b := net.Pipe()
						b.Close()
						return a, nil
					}
				}
				s := telegramSession{ws: dial(tc.ws), fallback: dial(tc.back), logger: log.New(&out, "", 0)}
				if tc.early {
					s.stalls = map[string]telegramStall{tc.host: {until: time.Now().Add(time.Minute), parallel: true}}
				}
				if c := s.connect(tc.host, testDestination); c != nil {
					c.Close()
				}
				if line := out.String(); line != tc.want {
					t.Fatalf("log %q; want %q", line, tc.want)
				}
			})
		})
	}
}

func TestTelegramBlockedFallback(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		var out bytes.Buffer
		s := &telegramSession{ws: waitDeadline, logger: log.New(&out, "", 0)}
		for _, name := range []string{"", chatDC, chatDC, chatDC} {
			if s.connect(name, testDestination) != nil {
				t.Fatal("unexpected connection")
			}
		}
		if len(s.stalls) > 0 || out.Len() > 0 {
			t.Fatal("disabled fallback must not be armed or reported")
		}
	})
}

func TestTelegramFileRecoverySelectedWarpOnly(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		var logbuf bytes.Buffer
		var calls, backups int
		primary := func(context.Context, string) (net.Conn, error) { calls++; a, b := net.Pipe(); b.Close(); return a, nil }
		s := &telegramSession{ws: primary, logger: log.New(&logbuf, "", 0)}
		s.recoverFiles = true
		if s.fileRoute(telegramMedia2) != nil {
			t.Fatal("fallback forbidden")
		}
		s.fallback = func(_ context.Context, dest string) (net.Conn, error) {
			if dest != testDestination {
				t.Fatal("wrong endpoint")
			}
			backups++
			a, b := net.Pipe()
			b.Close()
			return a, nil
		}
		if s.fileRoute(telegramChat2) != nil || s.fileRoute(telegramChat4) != nil || s.fileRoute(telegramMedia4) != &s.media4 {
			t.Fatal("invalid scope")
		}
		s.fileRoute(telegramMedia2).observe("media_silent")
		s.connect(telegramMedia4, testDestination).Close()
		s.connect(telegramChat2, testDestination).Close()
		s.connect(telegramMedia2, testDestination).Close()
		if calls != 2 || backups != 1 || !bytes.Contains(logbuf.Bytes(), []byte("files=warp reason=media_silent")) || bytes.Contains(logbuf.Bytes(), []byte(testDestination)) {
			t.Fatal("wrong recovery or unsafe log", calls, backups, logbuf.String())
		}
		s.recoverFiles = false
		s.connect(telegramMedia2, testDestination).Close()
		s.recoverFiles = true
		time.Sleep(telegramFileReserve)
		s.connect(telegramMedia2, testDestination).Close()
		if calls != 4 || backups != 1 {
			t.Fatal("route persisted or changed another mode")
		}
	})
}
