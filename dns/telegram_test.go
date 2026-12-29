package main

import (
	"bytes"
	"context"
	"crypto/aes"
	"crypto/cipher"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/netip"
	"os"
	"slices"
	"testing"
	"time"
)

func TestTelegramBridgeMatchesCatalog(t *testing.T) {
	var services struct {
		Telegram struct {
			Networks []netip.Prefix `json:"ip_cidr"`
		} `json:"telegram"`
	}
	data, err := os.ReadFile("../profiles/services.json")
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(data, &services); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(telegramRanges, services.Telegram.Networks) {
		t.Fatalf("Telegram bridge %v, catalog %v", telegramRanges, services.Telegram.Networks)
	}
	for _, adjacent := range []string{"95.161.76.99", "95.161.76.101"} {
		for _, prefix := range telegramRanges {
			if prefix.Contains(netip.MustParseAddr(adjacent)) {
				t.Fatalf("unexpected Telegram bridge destination %s", adjacent)
			}
		}
	}
}

// Obfuscated abridged framing, as used for direct connections by Telegram Desktop.
func desktopInit(dc int16) []byte {
	init := make([]byte, 64)
	for i := range init {
		init[i] = byte(i + 1)
	}
	binary.LittleEndian.PutUint32(init[56:], 0xefefefef)
	binary.LittleEndian.PutUint16(init[60:], uint16(dc))
	block, _ := aes.NewCipher(init[8:40])
	var wire [64]byte
	cipher.NewCTR(block, init[40:56]).XORKeyStream(wire[:], init)
	copy(wire[:56], init[:56])
	return wire[:]
}

func TestTelegramRelay(t *testing.T) {
	for _, tc := range []struct {
		name    string
		dc      int16
		host    string
		wsFails bool
	}{
		{"chat DC2", 2, "venus.web.telegram.org", false},
		{"chat DC4", 4, "vesta.web.telegram.org", false},
		{"media DC2", -2, "venus-1.web.telegram.org", false},
		{"media DC4", -4, "vesta-1.web.telegram.org", false},
		{"unavailable", 4, "vesta.web.telegram.org", true}, {"other DC", 1, "", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			client, local := net.Pipe()
			defer client.Close()
			remote, up := net.Pipe()
			defer remote.Close()
			client.SetDeadline(time.Now().Add(2 * time.Second))
			remote.SetDeadline(time.Now().Add(2 * time.Second))
			result := make(chan []string, 1)
			go func() {
				defer local.Close()
				var attempts []string
				session := &telegramSession{ws: func(_ context.Context, host string) (net.Conn, error) {
					attempts = append(attempts, host)
					if tc.wsFails {
						return nil, errors.New("upgrade failed")
					}
					return up, nil
				}, fallback: func(_ context.Context, dest string) (net.Conn, error) {
					attempts = append(attempts, dest)
					return up, nil
				}}
				session.relay(local)
				result <- attempts
			}()
			go func() { client.Write([]byte{5, 1, 0}) }()
			var method [2]byte
			if _, err := io.ReadFull(client, method[:]); err != nil || method != [2]byte{5, 0} {
				t.Fatal(method, err)
			}
			go func() { client.Write([]byte{5, 1, 0, 1, 149, 154, 167, 50, 1, 187}) }()
			var grant [10]byte
			if _, err := io.ReadFull(client, grant[:]); err != nil || grant[1] != 0 {
				t.Fatal(grant, err)
			}
			payload := append(desktopInit(tc.dc), bytes.Repeat([]byte{0xce}, 70000)...)
			go func() { client.Write(payload[:11]); client.Write(payload[11:]) }()
			observed := make([]byte, len(payload))
			if _, err := io.ReadFull(remote, observed); err != nil || !bytes.Equal(observed, payload) {
				t.Fatal("corrupt upload", err)
			}
			go func() { remote.Write([]byte("reply")); remote.Close() }()
			var answer [5]byte
			if _, err := io.ReadFull(client, answer[:]); err != nil || string(answer[:]) != "reply" {
				t.Fatal(answer, err)
			}
			client.Close()
			var want []string
			if tc.host != "" {
				want = append(want, tc.host)
			}
			if tc.wsFails || tc.host == "" {
				want = append(want, "149.154.167.50:443")
			}
			select {
			case got := <-result:
				if len(got) != len(want) {
					t.Fatalf("routes %v, want %v", got, want)
				}
				for i := range got {
					if got[i] != want[i] {
						t.Fatalf("routes %v, want %v", got, want)
					}
				}
			case <-time.After(time.Second):
				t.Fatal("relay still running after close")
			}
		})
	}
}

func TestTelegramSOCKSRejectsOtherDestinations(t *testing.T) {
	for name, request := range map[string][]byte{
		"other IPv4":    {5, 1, 0, 1, 192, 0, 2, 1, 1, 187},
		"UDP associate": {5, 3, 0, 1},
		"domain":        {5, 1, 0, 3},
	} {
		t.Run(name, func(t *testing.T) {
			client, server := net.Pipe()
			defer client.Close()
			client.SetDeadline(time.Now().Add(time.Second))
			go func() { defer server.Close(); telegramDestination(server) }()
			if _, err := client.Write([]byte{5, 1, 0}); err != nil {
				t.Fatal(err)
			}
			var method [2]byte
			if _, err := io.ReadFull(client, method[:]); err != nil {
				t.Fatal(err)
			}
			if _, err := client.Write(request); err != nil {
				t.Fatal(err)
			}
			var reply [10]byte
			if _, err := io.ReadFull(client, reply[:]); err != nil || reply[0] != 5 || reply[1] == 0 {
				t.Fatalf("forbidden request: reply %v, error %v", reply, err)
			}
		})
	}
}

type telegramFrames struct {
	net.Conn
	frames [][]byte
	short  bool
}

func (f *telegramFrames) Write(p []byte) (int, error) {
	if f.short {
		return 1, nil
	}
	f.frames = append(f.frames, bytes.Clone(p))
	return len(p), nil
}

func TestTelegramMediaRequestBatches(t *testing.T) {
	f := new(telegramFrames)
	ws := &telegramSocket{Conn: f, media: true}
	for _, size := range []int{0, 64, 81, 128, 129, 400, 2048, 2049, 4461, 15272, 32768, 65536} {
		p := make([]byte, size)
		for i := range p {
			p[i] = byte(i)
		}
		f.frames = nil
		n, err := ws.Write(p)
		if err != nil || n != size || !bytes.Equal(p, bytes.Join(f.frames, nil)) {
			t.Fatalf("batch %d changed: wrote %d bytes, %v", size, n, err)
		}
		for _, frame := range f.frames {
			if len(frame) == 0 || (size <= 32768 && len(frame) > 128) {
				t.Fatalf("batch %d has a %d-byte frame", size, len(frame))
			}
		}
		if (size == 64 || size > 32768) && len(f.frames) != 1 {
			t.Fatalf("unexpected split of %d-byte write", size)
		}
	}
}

func TestTelegramStaysFramedDuringFileTransfer(t *testing.T) {
	f := &telegramFrames{}
	ws := &telegramSocket{Conn: f}
	for round := 0; round < 32; round++ {
		for _, size := range []int{64, 80, 81, 89, 400, 2048, 2049, 32768} {
			original := bytes.Repeat([]byte{byte(round)}, size)
			f.frames = nil
			n, err := ws.Write(original)
			count := 1
			if size > 80 && size <= 2048 {
				count = 2
			}
			if err != nil || n != size || len(f.frames) != count || !bytes.Equal(bytes.Join(f.frames, nil), original) {
				t.Fatalf("round %d size %d: %d bytes in %d frames (%v)", round, size, n, len(f.frames), err)
			}
		}
	}
	f.short = true
	if n, err := ws.Write(make([]byte, 400)); n != 1 || !errors.Is(err, io.ErrShortWrite) {
		t.Fatalf("short write: %d %v", n, err)
	}
}
