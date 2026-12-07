package main

import (
	"bytes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestWarpReusesDeviceOfflineAndRoutesOuterUDPToBroker(t *testing.T) {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	priv, err := x509.MarshalPKCS8PrivateKey(key)
	if err != nil {
		t.Fatal(err)
	}
	pub, err := x509.MarshalPKIXPublicKey(&key.PublicKey)
	if err != nil {
		t.Fatal(err)
	}
	b64 := base64.StdEncoding.EncodeToString
	d := warpDevice{b64(priv), b64(pub), "192.0.2.1", []string{"192.0.2.2/32", "2001:db8::2/128"}}
	path := filepath.Join(t.TempDir(), "device.json")
	if err := saveWarp(path, d); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := warpConfig(path, 10991, 10992, &out); err != nil {
		t.Fatal(err)
	}
	var config struct {
		Inbounds []struct {
			Tag, Listen, Protocol string
			Port                  int
			Settings              struct {
				Address string
				Port    int
			}
		}
		Outbounds []struct {
			Tag, Protocol string
			Settings      struct {
				Address string
				Port    int
				Servers []struct {
					Address string
					Port    int
				}
			}
		}
		Routing struct {
			Rules []struct {
				InboundTag  []string
				OutboundTag string
			}
		}
	}
	if err = json.Unmarshal(out.Bytes(), &config); err != nil {
		t.Fatal(err)
	}
	relay := config.Inbounds[1]
	tunnel := config.Outbounds[0]
	if relay.Listen != "127.0.0.1" || relay.Settings.Address != d.Endpoint || relay.Settings.Port != 443 || tunnel.Protocol != "masque" || tunnel.Settings.Port != relay.Port || tunnel.Settings.Address != "127.0.0.1" {
		t.Fatal("incorrect MASQUE loopback transport")
	}
	rule := config.Routing.Rules[0]
	proxy := config.Outbounds[1]
	if rule.InboundTag[0] != relay.Tag || rule.OutboundTag != proxy.Tag || proxy.Protocol != "socks" || proxy.Settings.Servers[0].Port != 10991 {
		t.Fatal("outer connection bypassed broker")
	}
	if _, err = os.Stat(path + ".pending"); !os.IsNotExist(err) {
		t.Fatal("cached device initiated enrollment")
	}
}
