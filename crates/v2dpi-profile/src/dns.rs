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

/// Resolve unrelated names as usual and immediately refuse queries whose
/// explicit upstream requires a missing VLESS server.
pub fn without_vless(dns: &mut Value) {
    let Some(servers) = dns["servers"].as_array() else {
        return;
    };
    let blocked: Vec<String> = servers
        .iter()
        .filter(|s| s["detour"] == "vless")
        .filter_map(|s| s["tag"].as_str().map(str::to_owned))
        .collect();
    if blocked.is_empty() {
        return;
    }
    let unavailable = |name: &Value| {
        name.as_str()
            .is_some_and(|s| blocked.iter().any(|b| b == s))
    };
    let final_blocked = dns
        .get("final")
        .or_else(|| servers.first().and_then(|s| s.get("tag")))
        .is_some_and(unavailable);
    let Some(rules) = dns["rules"].as_array_mut() else {
        return;
    };
    for rule in rules.iter_mut().filter(|r| unavailable(&r["server"])) {
        let obj = rule.as_object_mut().expect("validated DNS rule");
        for k in [
            "server",
            "client_subnet",
            "disable_cache",
            "rewrite_ttl",
            "strategy",
        ] {
            obj.remove(k);
        }
        rule["action"] = json!("predefined");
        rule["rcode"] = json!("REFUSED");
    }
    if final_blocked {
        rules.push(json!({"action":"predefined","rcode":"REFUSED"}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vless_dns_fails_closed_without_losing_direct_exceptions() {
        let direct = json!({"domain_suffix":"example.com","server":"local"});
        let mut dns = json!({"servers":[{"tag":"private","detour":"vless"},{"tag":"local"}],
            "rules":[direct,{"domain":"secret.example.net","server":"private","disable_cache":true}],"final":"private"});
        without_vless(&mut dns);
        assert_eq!(
            dns["rules"],
            json!([direct,{"domain":"secret.example.net","action":"predefined","rcode":"REFUSED"},{"action":"predefined","rcode":"REFUSED"}])
        );
    }
}
