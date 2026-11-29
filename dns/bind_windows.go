package main

import (
	"golang.org/x/sys/windows"
	"math/bits"
)

// Winsock expects IP_UNICAST_IF (31) in network byte order for IPv4.
func bindInterface(fd uintptr, index int) error {
	return windows.SetsockoptInt(windows.Handle(fd), windows.IPPROTO_IP, 31, int(bits.ReverseBytes32(uint32(index))))
}
