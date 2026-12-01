/// Limits on the shared, portable portion of an editable profile.
pub const MAX_PROFILE_BYTES: usize = 1_000_000;
pub const MAX_LISTS: usize = 64;
pub const MAX_DPI_ARGUMENTS: usize = 1024;

pub const LIST_OPTIONS: &[&str] = &[
    "--hostlist",
    "--hostlist-exclude",
    "--ipset",
    "--ipset-exclude",
];
pub const PAYLOAD_OPTIONS: &[&str] = &[
    "--dpi-desync-fake-http",
    "--dpi-desync-fake-tls",
    "--dpi-desync-fake-unknown",
    "--dpi-desync-fake-syndata",
    "--dpi-desync-fake-quic",
    "--dpi-desync-fake-wireguard",
    "--dpi-desync-fake-dht",
    "--dpi-desync-fake-discord",
    "--dpi-desync-fake-stun",
    "--dpi-desync-fake-unknown-udp",
    "--dpi-desync-split-seqovl-pattern",
    "--dpi-desync-fakedsplit-pattern",
    "--dpi-desync-udplen-pattern",
];
