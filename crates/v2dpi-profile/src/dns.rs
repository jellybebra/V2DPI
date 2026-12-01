use serde_json::{json, Value};

// A profile can override the same loopback address with its own explicit port.
fn managed(server: &Value) -> bool {
    server["type"] == "tcp"
        && server["tag"] == "direct-doh"
        && server["server"] == "127.0.0.1"
        && server.get("server_port").is_none()
}

pub fn uses_local_dns(dns: &Value) -> bool {
    dns["servers"]
        .as_array()
        .is_some_and(|servers| servers.iter().any(managed))
}

pub fn set_local_dns_port(servers: &mut [Value], port: u16) {
    for server in servers.iter_mut().filter(|s| managed(s)) {
        server["server_port"] = json!(port);
    }
}
