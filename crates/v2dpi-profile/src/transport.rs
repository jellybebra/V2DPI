//! Translate profile exits to local transports. An unavailable exit always rejects.
use serde_json::{json, Value};

pub fn uses(routing: &Value, dns: &Value, tag: &str) -> bool {
    fn matches(rule: &Value, tag: &str) -> bool {
        rule["outbound"] == tag
            || rule["rules"]
                .as_array()
                .is_some_and(|rs| rs.iter().any(|r| matches(r, tag)))
    }
    if routing["final"] == tag || matches(routing, tag) {
        return true;
    }
    let Some(servers) = dns["servers"].as_array() else {
        return false;
    };
    let mut pending = Vec::new();
    if let Some(name) = dns["final"]
        .as_str()
        .or_else(|| servers.first().and_then(|s| s["tag"].as_str()))
    {
        pending.push(name);
    }
    if let Some(name) = routing["default_domain_resolver"].as_str() {
        pending.push(name);
    }
    for source in [dns, routing] {
        let mut rules = vec![source];
        while let Some(rule) = rules.pop() {
            if let Some(name) = rule["server"].as_str() {
                pending.push(name);
            }
            if let Some(children) = rule["rules"].as_array() {
                rules.extend(children);
            }
        }
    }
    let mut visited = std::collections::HashSet::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        if let Some(s) = servers.iter().find(|s| s["tag"] == name) {
            if s["detour"] == tag {
                return true;
            }
            if let Some(bootstrap) = s["domain_resolver"].as_str() {
                pending.push(bootstrap);
            }
        }
    }
    false
}

pub fn outbound(tag: &str, port: u16) -> Value {
    if port == 0 {
        json!({"tag":tag, "type":"block"})
    } else {
        json!({"tag":tag, "type":"socks", "server":"127.0.0.1", "server_port":port, "version":"5"})
    }
}

// WARP's outer connection also needs DPI handling when the user's profile
// contains no site-specific zapret strategy. Limit both sections to its SNI.
pub fn dpi_arguments<'a>(routing: &Value, dns: &Value, site: &'a [String]) -> Vec<&'a str> {
    let mut args = Vec::new();
    if uses(routing, dns, "warp") {
        args.extend([
            "--filter-tcp=443",
            "--hostlist-domains=api.cloudflareclient.com",
            "--dpi-desync=fake",
            "--dpi-desync-repeats=12",
            "--dpi-desync-fooling=ts",
            "--dpi-desync-ts-increment=-600000",
            "--dpi-desync-fake-tls=[списки]/tls_clienthello_www_google_com.bin",
            "--new",
            "--filter-udp=443",
            "--filter-l7=quic",
            "--hostlist-domains=consumer-masque-proxy.cloudflareclient.com",
            "--dpi-desync=fake",
            "--dpi-desync-repeats=6",
            "--dpi-desync-fake-quic=[списки]/quic_initial_www_google_com.bin",
        ]);
        if !site.is_empty() {
            args.push("--new");
        }
    }
    args.extend(site.iter().map(String::as_str));
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_vless_and_warp_never_fall_back_to_direct() {
        for tag in ["vless", "warp"] {
            assert_eq!(outbound(tag, 0), json!({"tag":tag, "type":"block"}));
            assert_eq!(outbound(tag, 34019)["server_port"], 34019);
        }
    }
    #[test]
    fn only_reachable_dns_upstreams_activate_a_tunnel() {
        let route = json!({"final":"direct","rules":[]});
        let mut dns =
            json!({"final":"local","servers":[{"tag":"local"},{"tag":"private","detour":"warp"}]});
        assert!(!uses(&route, &dns, "warp"));
        dns["servers"][0]["domain_resolver"] = json!("private");
        assert!(uses(&route, &dns, "warp"));
        dns["servers"][0]["domain_resolver"] = json!("local");
        assert!(!uses(&route, &dns, "warp"));
    }
    #[test]
    fn serverless_presets_have_no_vless_dependencies() {
        for (text, warp) in [
            (include_str!("../../../profiles/direct-zapret.json"), false),
            (include_str!("../../../profiles/warp-zapret.json"), true),
        ] {
            let p: Value = serde_json::from_str(text).unwrap();
            assert!(!uses(&p["routing"], &p["dns"], "vless"));
            assert_eq!(uses(&p["routing"], &p["dns"], "warp"), warp);
            assert!(uses(&p["routing"], &p["dns"], "dpi"));
        }
    }
}
