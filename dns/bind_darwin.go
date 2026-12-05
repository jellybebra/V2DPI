package main

import (
	"context"
	"net"
	"os/exec"
	"strings"

	"golang.org/x/sys/unix"
)

func bindInterface(fd uintptr, index int) error {
	return unix.SetsockoptInt(int(fd), unix.IPPROTO_IP, unix.IP_BOUND_IF, index)
}

func interfaceDNS(ctx context.Context, dev *net.Interface) ([]net.IP, error) {
	raw, err := exec.CommandContext(ctx, "/usr/sbin/ipconfig", "getoption", dev.Name, "domain_name_server").Output()
	if err != nil {
		return nil, err
	}
	var ips []net.IP
	for _, addr := range strings.FieldsFunc(string(raw), func(r rune) bool { return r == ',' || r == ' ' || r == '\n' || r == '\t' }) {
		ips = append(ips, net.ParseIP(addr))
	}
	return ips, nil
}
