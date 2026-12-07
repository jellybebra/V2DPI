// Device enrollment and loopback Xray configuration for Cloudflare WARP over MASQUE.
package main

import (
	"bytes"
	"crypto/ecdh"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"time"
)

type warpDevice struct {
	PrivateKey string
	PeerKey    string
	Endpoint   string
	Addresses  []string
}

type warpRegistration struct {
	ID     string
	Token  string
	Config struct {
		Peers []struct {
			PublicKey string `json:"public_key"`
			Endpoint  struct{ V4 string }
		}
		Interface struct{ Addresses struct{ V4, V6 string } }
	}
}

func warpRequest(client *http.Client, method, path, token string, data map[string]string) (warpRegistration, error) {
	var result warpRegistration
	body, err := json.Marshal(data)
	if err != nil {
		return result, err
	}
	req, err := http.NewRequest(method, "https://api.cloudflareclient.com/v0a4471/reg"+path, bytes.NewReader(body))
	if err != nil {
		return result, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("CF-Client-Version", "a-6.35-4471")
	req.Header.Set("User-Agent", "V2DPI")
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := client.Do(req)
	if err != nil {
		return result, err
	}
	defer resp.Body.Close()
	if resp.StatusCode/100 != 2 {
		return result, fmt.Errorf("Cloudflare WARP: HTTP %d", resp.StatusCode)
	}
	err = json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&result)
	return result, err
}

type warpEnrollment struct {
	ID, Token, PrivateKey, PublicKey string
}

func beginWarp(client *http.Client) (warpEnrollment, error) {
	var p warpEnrollment
	boot, err := ecdh.X25519().GenerateKey(rand.Reader)
	if err != nil {
		return p, err
	}
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		return p, err
	}
	priv, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		return p, err
	}
	pub, err := x509.MarshalPKIXPublicKey(&key.PublicKey)
	if err != nil {
		return p, err
	}
	serial := make([]byte, 8)
	if _, err = rand.Read(serial); err != nil {
		return p, err
	}
	b64 := base64.StdEncoding.EncodeToString
	registered, err := warpRequest(client, "POST", "", "", map[string]string{
		"key": b64(boot.PublicKey().Bytes()), "tos": time.Now().UTC().Format(time.RFC3339Nano),
		"key_type": "curve25519", "tunnel_type": "wireguard", "model": "V2DPI",
		"serial": hex.EncodeToString(serial), "locale": "en_US", "install_id": "", "fcm_token": "",
	})
	if err != nil {
		return p, err
	}
	if registered.ID == "" || strings.ContainsAny(registered.ID, "/?#") || registered.Token == "" {
		return p, errors.New("Cloudflare WARP: incomplete registration")
	}
	return warpEnrollment{registered.ID, registered.Token, b64(priv), b64(pub)}, nil
}

func enrollWarp(path string, dpi int) (warpDevice, error) {
	var dev warpDevice
	proxy := &url.URL{Scheme: "socks5", Host: fmt.Sprintf("127.0.0.1:%d", dpi)}
	transport := &http.Transport{Proxy: http.ProxyURL(proxy)}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport, Timeout: 12 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	// Keep the first successful POST across interrupted starts; PATCH is safe to repeat.
	var pending warpEnrollment
	b, err := os.ReadFile(path + ".pending")
	switch {
	case err == nil:
		err = json.Unmarshal(b, &pending)
	case errors.Is(err, os.ErrNotExist):
		pending, err = beginWarp(client)
		if err == nil {
			err = saveWarp(path+".pending", pending)
		}
	}
	if err != nil {
		return dev, err
	}
	enrolled, err := warpRequest(client, "PATCH", "/"+url.PathEscape(pending.ID), pending.Token, map[string]string{"key": pending.PublicKey, "key_type": "secp256r1", "tunnel_type": "masque"})
	if err != nil {
		return dev, err
	}
	if len(enrolled.Config.Peers) == 0 {
		return dev, errors.New("Cloudflare WARP: missing peer")
	}
	peer := enrolled.Config.Peers[0]
	host, _, err := net.SplitHostPort(peer.Endpoint.V4)
	if err != nil {
		return dev, err
	}
	addrs := enrolled.Config.Interface.Addresses
	peerKey := peer.PublicKey
	if block, _ := pem.Decode([]byte(peerKey)); block != nil {
		peerKey = base64.StdEncoding.EncodeToString(block.Bytes)
	}
	dev = warpDevice{pending.PrivateKey, peerKey, host, []string{addrs.V4 + "/32", addrs.V6 + "/128"}}
	return dev, dev.validate()
}

func (d warpDevice) validate() error {
	if net.ParseIP(d.Endpoint).To4() == nil || len(d.Addresses) != 2 {
		return errors.New("Cloudflare WARP: invalid endpoint")
	}
	for _, a := range d.Addresses {
		if _, _, err := net.ParseCIDR(a); err != nil {
			return errors.New("Cloudflare WARP: invalid tunnel address")
		}
	}
	peer, err := base64.StdEncoding.DecodeString(d.PeerKey)
	if err != nil {
		return err
	}
	if _, err = x509.ParsePKIXPublicKey(peer); err != nil {
		return errors.New("Cloudflare WARP: invalid peer key")
	}
	key, err := base64.StdEncoding.DecodeString(d.PrivateKey)
	if err != nil {
		return err
	}
	if _, err = x509.ParsePKCS8PrivateKey(key); err != nil {
		return errors.New("Cloudflare WARP: invalid device key")
	}
	return nil
}

// The caller supplies a directory writable only by the privileged network worker.
func loadWarp(path string, dpi int) (warpDevice, error) {
	var d warpDevice
	b, err := os.ReadFile(path)
	if err == nil {
		if err = json.Unmarshal(b, &d); err != nil {
			return d, err
		}
		return d, d.validate()
	}
	if !errors.Is(err, os.ErrNotExist) {
		return d, err
	}
	d, err = enrollWarp(path, dpi)
	if err != nil {
		return d, err
	}
	if err = saveWarp(path, d); err == nil {
		err = os.Remove(path + ".pending")
	}
	return d, err
}

func saveWarp(path string, value any) error {
	tmp, err := os.CreateTemp(filepath.Dir(path), ".warp-*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	err = json.NewEncoder(tmp).Encode(value)
	if closeErr := tmp.Close(); err == nil {
		err = closeErr
	}
	if err == nil {
		err = os.Rename(tmp.Name(), path)
	}
	return err
}

func warpConfig(path string, dpi, port int, out io.Writer) error {
	if dpi < 1 || dpi > 65535 || port < 1 || port > 65535 || path == "" {
		return errors.New("invalid WARP configuration")
	}
	d, err := loadWarp(path, dpi)
	if err != nil {
		return err
	}
	relay, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		return err
	}
	defer relay.Close()
	local := relay.LocalAddr().(*net.UDPAddr).Port
	type obj = map[string]any
	// QUIC packets emitted by MASQUE enter a fixed-destination UDP listener.
	// The second outbound carries those packets through the existing DPI broker.
	stream := obj{
		"network": "masque", "security": "tls",
		"tlsSettings":    obj{"serverName": "consumer-masque-proxy.cloudflareclient.com", "alpn": []string{"h3"}},
		"masqueSettings": obj{"warp": obj{"privateKey": d.PrivateKey, "publicKey": d.PeerKey, "address": d.Addresses}},
	}
	config := obj{
		"log": obj{"loglevel": "warning", "access": "none"},
		"inbounds": []obj{
			{"tag": "sites", "listen": "127.0.0.1", "port": port, "protocol": "socks", "settings": obj{"udp": true}},
			{"tag": "outer", "listen": "127.0.0.1", "port": local, "protocol": "dokodemo-door",
				"settings": obj{"network": "udp", "address": d.Endpoint, "port": 443}},
		},
		"outbounds": []obj{
			{"tag": "warp", "protocol": "masque", "settings": obj{"address": "127.0.0.1", "port": local}, "streamSettings": stream},
			{"tag": "dpi", "protocol": "socks", "settings": obj{"servers": []obj{{"address": "127.0.0.1", "port": dpi}}}},
		},
		"routing": obj{"rules": []obj{{"type": "field", "inboundTag": []string{"outer"}, "outboundTag": "dpi"}}},
	}
	return json.NewEncoder(out).Encode(config)
}
