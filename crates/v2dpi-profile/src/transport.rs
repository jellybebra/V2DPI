//! Translate profile exits to local transports. An unavailable exit always rejects.
use serde_json::{json, Value};

/// Apply only to a copy of the built-in policy when no VLESS server is
/// selected. Google sign-in and OAuth also serve unrelated applications.
/// A failed connection to a selected server must never trigger this change.
pub fn serverless_builtin(routing: &mut Value) {
    let Some(rules) = routing.get_mut("rules").and_then(Value::as_array_mut) else {
        return;
    };
    for rule in rules {
        if rule["outbound"] != "vless" {
            continue;
        }
        let Some(names) = rule.get_mut("domain").and_then(Value::as_array_mut) else {
            continue;
        };
        // Personal overrides are separate rules, even for these same names.
        if names.iter().any(|d| d == "gemini.google.com") {
            names.retain(|d| d != "accounts.google.com" && d != "www.googleapis.com");
        }
    }
}

pub fn uses(routing: &Value, dns: &Value, fallback: Option<&str>, tag: &str) -> bool {
    fn exit(value: &Value, tag: &str) -> bool {
        value == tag
            || value
                .as_str()
                .is_some_and(|s| crate::wireguard::matches(s, tag))
    }
    fn matches(rule: &Value, tag: &str) -> bool {
        exit(&rule["outbound"], tag)
            || rule["rules"]
                .as_array()
                .is_some_and(|rs| rs.iter().any(|r| matches(r, tag)))
    }
    if exit(&routing["final"], tag)
        || matches(routing, tag)
        || (fallback == Some(tag) && matches(routing, "telegram-ws"))
    {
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
            if exit(&s["detour"], tag) {
                return true;
            }
            if let Some(bootstrap) = s["domain_resolver"].as_str() {
                pending.push(bootstrap);
            }
        }
    }
    false
}

pub fn telegram_fallback<'a>(routing: &'a Value, configured: Option<&'a str>) -> Option<&'a str> {
    configured.or_else(|| routing["final"].as_str())
}

/// Only an available WARP fallback may recover interrupted file connections.
pub fn telegram_config(
    port: u16,
    fallback_tag: Option<&str>,
    dpi: u16,
    vless: u16,
    warp: Option<u16>,
) -> Value {
    let fallback = match fallback_tag {
        Some("direct") => "direct".to_owned(),
        Some("dpi") if dpi != 0 => dpi.to_string(),
        Some("vless") if vless != 0 => vless.to_string(),
        Some("warp") => warp
            .filter(|&port| port != 0)
            .map(|p| p.to_string())
            .unwrap_or_else(|| "block".to_owned()),
        _ => "block".to_owned(),
    };
    let recover_files = fallback_tag == Some("warp") && fallback != "block";
    json!({"port":port, "fallback":fallback, "recoverFiles":recover_files})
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
pub fn dpi_arguments<'a>(
    routing: &Value,
    dns: &Value,
    fallback: Option<&str>,
    site: &'a [String],
) -> Vec<&'a str> {
    let mut args = Vec::new();
    if uses(routing, dns, fallback, "warp") {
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
    fn serverless_only_releases_shared_google_names_from_the_builtin_vless_rule() {
        let mut routing = json!({"rules":[
            {"domain_suffix":["accounts.google.com"], "outbound":"vless"},
            {"domain":["www.googleapis.com"], "outbound":"vless"},
            {"domain":["gemini.google.com","accounts.google.com","www.googleapis.com","ecs.office.com"], "outbound":"vless"},
            {"domain":["gemini.google.com","accounts.google.com","www.googleapis.com"], "outbound":"wireguard-warp"}
        ],"final":"warp"});
        let mut expected = routing.clone();
        expected["rules"][2]["domain"] = json!(["gemini.google.com", "ecs.office.com"]);
        serverless_builtin(&mut routing);
        assert_eq!(routing, expected);
    }

    #[test]
    fn wireguard_default_always_needs_warp() {
        for hop in ["warp", "vless"] {
            let route = json!({"final": format!("wireguard-{hop}"), "rules":[]});
            assert!(uses(&route, &Value::Null, None, "warp"));
            assert!(!uses(&route, &Value::Null, None, "vless"));
            assert!(uses(&route, &Value::Null, None, "wireguard"));
        }
    }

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
        assert!(!uses(&route, &dns, None, "warp"));
        dns["servers"][0]["domain_resolver"] = json!("private");
        assert!(uses(&route, &dns, None, "warp"));
        dns["servers"][0]["domain_resolver"] = json!("local");
        assert!(!uses(&route, &dns, None, "warp"));
    }
    #[test]
    fn telegram_fallback_activates_only_for_profiles_with_a_ws_rule() {
        let mut routing = json!({"final":"direct","rules":[]});
        let dns = json!({"servers":[]});
        assert!(!uses(&routing, &dns, Some("vless"), "vless"));
        routing["rules"] = json!([{"network":"tcp","outbound":"telegram-ws"}]);
        assert!(uses(&routing, &dns, Some("vless"), "vless"));
        assert!(!uses(&routing, &dns, None, "vless"));
        assert_eq!(telegram_fallback(&routing, None), Some("direct"));
        assert_eq!(telegram_fallback(&routing, Some("vless")), Some("vless"));
    }

    #[test]
    fn telegram_fallback_uses_the_selected_transport() {
        for (tag, fallback) in [
            ("direct", "direct"),
            ("warp", "32104"),
            ("dpi", "32102"),
            ("vless", "32103"),
        ] {
            let config = telegram_config(32101, Some(tag), 32102, 32103, Some(32104));
            assert_eq!(config["fallback"], fallback);
            assert_eq!(config["recoverFiles"], tag == "warp");
            for missing in [None, Some(0)] {
                assert_eq!(
                    telegram_config(32101, Some(tag), 0, 0, missing)["recoverFiles"],
                    false
                );
            }
            if tag != "direct" {
                assert_eq!(
                    telegram_config(32101, Some(tag), 0, 0, None)["fallback"],
                    "block"
                );
            }
        }
    }

    #[test]
    fn serverless_presets_have_no_vless_dependencies() {
        for (id, warp) in [("direct-zapret", false), ("warp-zapret", true)] {
            let p = crate::bundled::profile(id).unwrap();
            assert!(!uses(&p["routing"], &p["dns"], None, "vless"));
            assert_eq!(uses(&p["routing"], &p["dns"], None, "warp"), warp);
            assert!(uses(&p["routing"], &p["dns"], None, "dpi"));
            assert_eq!(uses(&p["routing"], &p["dns"], None, "telegram-ws"), !warp);
        }
    }
}
