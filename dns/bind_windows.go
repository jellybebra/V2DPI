package main

import (
	"context"
	"math/bits"
	"net"
	"unsafe"

	"golang.org/x/sys/windows"
)

// Winsock expects IP_UNICAST_IF (31) in network byte order for IPv4.
func bindInterface(fd uintptr, index int) error {
	return windows.SetsockoptInt(windows.Handle(fd), windows.IPPROTO_IP, 31, int(bits.ReverseBytes32(uint32(index))))
}

func interfaceDNS(ctx context.Context, dev *net.Interface) ([]net.IP, error) {
	size := uint32(15000)
	for {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		buf := make([]byte, size)
		first := (*windows.IpAdapterAddresses)(unsafe.Pointer(&buf[0]))
		err := windows.GetAdaptersAddresses(windows.AF_INET, 0, 0, first, &size)
		if err == windows.ERROR_BUFFER_OVERFLOW && size > uint32(len(buf)) {
			continue
		}
		if err != nil {
			return nil, err
		}
		for a := first; a != nil; a = a.Next {
			if a.IfIndex == uint32(dev.Index) {
				var ips []net.IP
				for ns := a.FirstDnsServerAddress; ns != nil; ns = ns.Next {
					ips = append(ips, ns.Address.IP())
				}
				return ips, nil
			}
		}
		return nil, nil
	}
}
