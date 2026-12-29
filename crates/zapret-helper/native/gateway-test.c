// Exercise the patched sender on local sockets without opening utun or BPF.
#include <assert.h>
#include "macsend.c"

int main(void)
{
	int control[2], tunnel[2], frames[2];
	assert(!socketpair(AF_UNIX, SOCK_DGRAM, 0, control));
	assert(!socketpair(AF_UNIX, SOCK_DGRAM, 0, tunnel));
	assert(!socketpair(AF_UNIX, SOCK_DGRAM, 0, frames));
	assert(dup2(control[1], STDIN_FILENO) == STDIN_FILENO);
	bpf_fd = frames[0];
	gateway6_follows_v4 = true;
	alarm(5);
	for (int i = 0; i < 32; ++i)
	{
		uint8_t mac[6] = {2, 0, 0, 0, 0, 1 + i % 2}, ack[7], frame[128];
		assert(send(control[0], mac, 6, 0) == 6);
		assert(write(tunnel[0], "x", 1) == 1);
		assert(macsend_wait(tunnel[1]));
		assert(recv(control[0], ack, sizeof(ack), 0) == 6 && !memcmp(ack, mac, 6));
		assert(read(tunnel[1], frame, 1) == 1);
		struct ip packet = {.ip_v = 4, .ip_hl = 5};
		assert(macsend_packet(AF_INET, &packet, sizeof(packet)));
		assert(read(frames[1], frame, sizeof(frame)) == ETHER_HDR_LEN + sizeof(packet));
		assert(!memcmp(frame, mac, 6) && !memcmp(gateway6_mac, mac, 6));
	}
	assert(write(control[0], "bad", 3) == 3);
	assert(!macsend_wait(tunnel[1]));
	return 0;
}
