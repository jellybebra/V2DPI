//! Single source for the offline catalog, the signed v3 payload and portable exports.
//! Expand compatibility templates locally. Downloaded catalogs are already expanded.
use serde_json::{json, Value};
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Direct,
    Warp,
    Blocked,
    Mixed,
    Discord,
    Telegram,
    ExceptRu,
    All,
}

use Mode::*;

// Preserve IDs and ordering for installed clients and saved selections.
const TEMPLATES: &[(&str, &str, Mode)] = &[
    ("direct-zapret", "Напрямую + zapret", Direct),
    ("warp-zapret", "WARP + zapret", Warp),
    ("blocked", "Заблокированное", Blocked),
    ("youtube-3ggl-direct", "Заблокированное + zapret", Mixed),
    (
        "discord-vless",
        "Заблокированное + zapret · Discord через VLESS",
        Discord,
    ),
    (
        "telegram-ws",
        "Заблокированное + zapret · Telegram через WS",
        Telegram,
    ),
    ("all-except-ru-vless", "Всё, кроме РФ", ExceptRu),
    ("all-vless", "Всё", All),
];

pub fn documents() -> impl Iterator<Item = (&'static str, Value)> {
    TEMPLATES
        .iter()
        .map(|&(id, name, mode)| (id, mode.document(name)))
}

pub fn profile(id: &str) -> Option<Value> {
    let &(_, name, mode) = TEMPLATES.iter().find(|t| t.0 == id)?;
    Some(mode.document(name))
}

static DOMAINS: LazyLock<std::collections::BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../profiles/domains.json")).expect("domains.json")
});

// A group can be shared by DNS, sing-box and zapret. Match semantics belong to
// the consumer: domain vs domain_suffix in sing-box, and ^ for exact zapret names.
fn expand(name: &str) -> Vec<String> {
    let (prefix, key) = if let Some(key) = name.strip_prefix("^@") {
        ("^", key)
    } else if let Some(key) = name.strip_prefix('@') {
        ("", key)
    } else {
        return vec![name.to_owned()];
    };
    let hosts = DOMAINS
        .get(key)
        .unwrap_or_else(|| panic!("unknown domain group: {key}"));
    assert!(!hosts.is_empty(), "empty domain group: {key}");
    hosts.iter().map(|host| format!("{prefix}{host}")).collect()
}

fn rules(source: &str) -> Value {
    fn resolve(rule: &mut Value) {
        for key in ["domain", "domain_suffix"] {
            let Some(field) = rule.get_mut(key) else {
                continue;
            };
            *field = match &*field {
                Value::String(name) => {
                    let names = expand(name);
                    if names.len() == 1 {
                        json!(names[0])
                    } else {
                        json!(names)
                    }
                }
                Value::Array(items) => json!(items
                    .iter()
                    .flat_map(|item| expand(item.as_str().expect("domain name")))
                    .collect::<Vec<_>>()),
                _ => panic!("expected domain or domain list"),
            };
        }
    }
    let mut groups: Value = serde_json::from_str(source).expect("catalog rules");
    for group in groups.as_object_mut().unwrap().values_mut() {
        match group {
            Value::Array(items) => items.iter_mut().for_each(resolve),
            rule => resolve(rule),
        }
    }
    groups
}

static SERVICES: LazyLock<Value> =
    LazyLock::new(|| rules(include_str!("../../../profiles/services.json")));

/// The legacy macOS helper also builds an offline fallback without a user document.
pub fn service_rules() -> &'static Value {
    &SERVICES
}

pub fn dns_rules() -> &'static Value {
    &DNS
}

static DNS_SOURCE: LazyLock<Value> =
    LazyLock::new(|| rules(include_str!("../../../profiles/dns.json")));
static DNS: LazyLock<Value> = LazyLock::new(|| {
    let mut dns = DNS_SOURCE.clone();
    // Build the probe list before allowing TCP on desktop backup caches.
    let probes: Vec<_> = dns["youtubeCaches"]["domain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| {
            let prefix = host
                .as_str()
                .unwrap()
                .strip_suffix(".googlevideo.com")
                .unwrap();
            format!("{prefix}.c.youtube.com")
        })
        .collect();
    dns["youtubeProbes"] = dns["youtubeCaches"].clone();
    dns["youtubeProbes"]["domain"] = json!(probes);
    // The player can request a backup directly even when its c.youtube.com
    // probe failed. Keep those probes and UDP closed. shared() uses DNS_SOURCE.
    let backups = DNS_SOURCE["youtubeBackupTcp"]["domain"].as_array().unwrap();
    dns["youtubeCaches"]["domain"]
        .as_array_mut()
        .unwrap()
        .retain(|host| !backups.contains(host));
    dns["youtubeRegionalTcp"]["domain"]
        .as_array_mut()
        .unwrap()
        .extend(backups.iter().cloned());
    let groups = dns["youtubeGroups"]
        .as_object_mut()
        .unwrap()
        .remove("groups")
        .unwrap();
    let groups: Vec<_> = groups
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            let name = g.as_str().unwrap();
            assert!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            );
            name
        })
        .collect();
    assert!(!groups.is_empty());
    dns["youtubeGroups"]["domain_regex"] = json!([format!(
        r"^rr[^.]*---sn-({})\.googlevideo\.com$",
        groups.join("|")
    )]);
    dns
});

/// Data only. Older v3 clients continue to read the expanded templates.
/// The mobile client builds its own transport settings from these lists.
pub fn shared() -> Value {
    let android: Value =
        serde_json::from_str(include_str!("../../../profiles/android.json")).expect("android.json");
    json!({
        "schema": 1,
        "domains": &*DOMAINS,
        "android": android,
        "telegramNetworks": SERVICES["telegram"]["ip_cidr"],
        "metaDirect": DNS_SOURCE["metaDirect"]["domain"],
        "youtube": {
            "blocked": DNS_SOURCE["youtubeCaches"]["domain"],
            "regionalTcp": DNS_SOURCE["youtubeRegionalTcp"]["domain"],
            "groups": DNS_SOURCE["youtubeGroups"]["groups"],
        },
    })
}

const CLOUDFLARE: &str = include_str!("../../../resources/cloudflare-ipv4.txt");
const CLOUDFRONT: &str = include_str!("../../../resources/cloudfront-ipv4.txt");
pub const VERCEL: &str = include_str!("../../../profiles/lists/vercel-ipv4.txt");

static ZAPRET: LazyLock<Value> = LazyLock::new(|| {
    let mut args: Vec<String> =
        serde_json::from_str(include_str!("../../../profiles/zapret.json")).expect("zapret.json");
    for arg in &mut args {
        if let Some((flag @ ("--hostlist-domains" | "--hostlist-exclude-domains"), hosts)) =
            arg.split_once('=')
        {
            let names = hosts.split(',').flat_map(expand).collect::<Vec<_>>();
            *arg = format!("{flag}={}", names.join(","));
        } else if arg == "--ipset-ip=@vercel-ipv4" {
            *arg = format!(
                "--ipset-ip={}",
                VERCEL.lines().collect::<Vec<_>>().join(",")
            );
        }
    }
    json!(args)
});

static LISTS: LazyLock<Value> = LazyLock::new(|| {
    let mut lists = json!({
        "cloudflare-ipv4.txt": CLOUDFLARE.replace("\r\n", "\n"),
        "cloudfront-ipv4.txt": CLOUDFRONT.replace("\r\n", "\n"),
    });
    // Normalize Git's Windows checkout without adding a trailing newline.
    macro_rules! include_lists {
        ($($name:literal),*) => {$(
            lists[$name] = include_str!(concat!("../../../profiles/lists/", $name))
                .replace("\r\n", "\n").into();
        )*};
    }
    include_lists!(
        "ipset-exclude-user.txt",
        "ipset-exclude.txt",
        "list-exclude-user.txt",
        "list-exclude.txt",
        "list-general-user.txt",
        "list-general.txt",
        "list-google.txt",
        "youtube-multidisorder.txt",
        "youtube-regional-cache.txt"
    );
    lists
});

impl Mode {
    fn document(self, name: &str) -> Value {
        let s = &*SERVICES;
        let dns = &*DNS;
        let zapret = !matches!(self, Blocked | ExceptRu | All);
        let mut routes = s["system"].as_array().unwrap().clone();
        routes.push(s["private"].clone());
        let mut servers = vec![dns["servers"]["direct-doh"].clone()];
        let mut queries = Vec::new();
        let (exit, resolver, default_dns) = match self {
            All | ExceptRu => {
                let mut local = vec!["localhost", "local", "home.arpa"];
                if self == ExceptRu {
                    local.splice(..0, ["ru", "xn--p1ai"]);
                }
                routes.extend([
                    s["sniff"].clone(),
                    json!({"domain_suffix":local, "outbound":"direct"}),
                    json!({"action":"resolve", "strategy":"ipv4_only"}),
                    s["private"].clone(),
                ]);
                if self == ExceptRu {
                    let ranges = include_str!("../../../profiles/ru-ipv4.txt");
                    routes.push(
                        json!({"ip_cidr":ranges.lines().collect::<Vec<_>>(), "outbound":"direct"}),
                    );
                }
                servers.push(dns["servers"]["vless-dns"].clone());
                queries.extend([
                    dns["ipv4"].clone(),
                    json!({"domain_suffix":local, "server":"direct-doh"}),
                ]);
                let resolver = if self == All {
                    "vless-dns"
                } else {
                    "direct-doh"
                };
                ("vless", resolver, "vless-dns")
            }
            _ => {
                let mixed = !matches!(self, Direct | Warp);
                self.services(&mut routes, mixed);
                if zapret {
                    queries.extend([dns["youtubeCaches"].clone(), dns["youtubeProbes"].clone()]);
                    // An NXDOMAIN for AAAA would also suppress the usable A record.
                    let mut empty = dns["ipv4"].clone();
                    empty["domain"] = dns["youtubeRegionalTcp"]["domain"].clone();
                    empty["domain_regex"] = dns["youtubeRegionalTcp"]["domain_regex"].clone();
                    queries.extend([empty, dns["youtubeRegionalTcp"].clone()]);
                } else {
                    queries.push(dns["youtubeGroups"].clone());
                }
                queries.push(dns["ipv4"].clone());
                if mixed {
                    servers.push(dns["servers"]["meta-vless"].clone());
                    if zapret {
                        queries.push(dns["metaDirect"].clone());
                    }
                    queries.push(dns["meta"].clone());
                }
                queries.push(dns["cloudflareTunnel"].clone());
                if self == Warp {
                    servers.push(dns["servers"]["warp-doh"].clone());
                    queries.push(dns["warpDirect"].clone());
                    ("warp", "warp-doh", "warp-doh")
                } else {
                    ("direct", "direct-doh", "direct-doh")
                }
            }
        };
        let mut doc = json!({
            "name":name, "fastRetry":true,
            "routing":{"final":exit, "default_domain_resolver":resolver, "rules":routes},
            "dns":{"final":default_dns, "strategy":"ipv4_only", "reverse_mapping":true,
                   "servers":servers, "rules":queries},
            "dpiArguments":["--filter-tcp=443","--skip"], "lists":{}
        });
        if zapret {
            doc["dpiArguments"] = ZAPRET.clone();
            doc["lists"] = LISTS.clone();
            doc["youtubeStartupRetry"] = true.into();
        }
        if self == Telegram {
            doc["telegramWsFallback"] = "vless".into();
        }
        doc
    }

    // Order is significant. In particular, keep the repeated LAN and site
    // exceptions on both sides of sniffing in the original v3 templates.
    fn services(self, routes: &mut Vec<Value>, mixed: bool) {
        let s = &*SERVICES;
        let zapret = self != Blocked;
        let ws = || {
            json!({"network":"tcp", "ip_cidr":s["telegram"]["ip_cidr"],
                           "port":[80,443,5222], "outbound":"telegram-ws"})
        };
        if self == Direct {
            routes.push(ws());
        }
        if self == Discord {
            routes.push(json!({"network":["tcp","udp"], "outbound":"vless",
                               "process_name":s["discordVoice"]["process_name"]}));
        }
        // P2P uses dynamic destination ports, including the voice ranges.
        add(
            routes,
            &[
                "bodycam",
                "githubAssets",
                "instagramQuic",
                "sniff",
                "epicApi",
            ],
        );
        if zapret {
            add(routes, &["zapretWeb", "steam"]);
        } else {
            add(routes, &["tunnelWeb"]);
        }
        if self == Discord {
            add(routes, &["discordTunnel"]);
        }
        if mixed {
            add(routes, &["office", "google", "fluxerSignaling"]);
        }
        add(routes, &["fluxerMedia"]);
        if mixed {
            add(routes, &["twitchApi"]);
        }
        add(routes, &["twitch"]);
        let mut groups = json!({"action":"reject", "no_drop":true, "port":443,
                                "domain_regex":DNS["youtubeGroups"]["domain_regex"]});
        if zapret {
            routes.push(json!({"action":"reject", "no_drop":true, "port":443,
                                "domain":DNS["youtubeProbes"]["domain"]}));
            routes.push(json!({"action":"reject", "no_drop":true, "port":443,
                               "domain":DNS["youtubeCaches"]["domain"]}));
            // A TUN initially carries only an IP. Pass the original TLS name to
            // the broker so it never guesses which cache a shared IP represents.
            for entry in DNS["youtubeTcpFallback"].as_array().unwrap() {
                let name = &entry["domain"];
                routes.push(json!({"network":"tcp", "port":443, "protocol":"tls",
                                   "domain":name, "override_address":name, "outbound":"dpi"}));
            }
            // The same regional family can contain both responsive and silent
            // caches on this network. Let TLS try every numbered host.
            groups["network"] = "udp".into();
            groups["domain"] = DNS["youtubeBackupTcp"]["domain"].clone();
            groups["domain_regex"] = DNS["youtubeRegionalTcp"]["domain_regex"].clone();
            routes.push(json!({"network":"tcp", "port":443,"outbound":"dpi",
                               "domain":DNS["youtubeRegionalTcp"]["domain"],
                               "domain_regex":DNS["youtubeRegionalTcp"]["domain_regex"]}));
        } else {
            groups["network"] = "tcp".into();
        }
        routes.push(groups);
        add(
            routes,
            &[if zapret {
                "youtubeQuic"
            } else {
                "youtubeTcpOnly"
            }],
        );
        add(
            routes,
            &["private", "githubAssets", "instagramQuic", "twitter"],
        );
        if zapret {
            add(routes, &["twitterVideo"]);
        }
        add(
            routes,
            &[
                "instagramTls",
                "vercelIngress",
                "cloudflareTunnel",
                "private",
            ],
        );
        if mixed {
            add(routes, &["tunnelDomains"]);
            if self == Telegram {
                routes.push(ws());
            }
            add(routes, &["telegram"]);
        }
        add(routes, &["pinterest"]);
        if self != Discord {
            add(routes, &["discordVoice"]);
        }
        add(routes, &["voicePorts", "youtubeKids"]);
        add(routes, &["socialAndVideo"]);
        if zapret {
            add(routes, &["soundcloud"]);
        }
        add(routes, &["cdnDomains"]);
        routes.push(json!({"ip_cidr":VERCEL.lines().collect::<Vec<_>>(), "outbound":"dpi"}));
        for (ranges, network, port) in [
            (CLOUDFLARE, "tcp", json!([80, 443, 8443])),
            (CLOUDFLARE, "udp", json!(443)),
            (CLOUDFRONT, "udp", json!(443)),
            (CLOUDFRONT, "tcp", json!([80, 443])),
        ] {
            routes.push(json!({"ip_cidr":ranges.lines().collect::<Vec<_>>(),
                               "network":network, "port":port, "outbound":"dpi"}));
        }
        if self == Blocked {
            for rule in routes {
                if rule["outbound"] == "dpi" {
                    rule["outbound"] = "vless".into();
                    rule.as_object_mut().unwrap().remove("override_address");
                }
            }
        }
    }
}

fn add(routes: &mut Vec<Value>, names: &[&str]) {
    for name in names {
        match &SERVICES[name] {
            Value::Array(group) => routes.extend_from_slice(group),
            rule @ Value::Object(_) => routes.push(rule.clone()),
            _ => panic!("missing service group: {name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_rules_are_data_only_and_reference_existing_groups() {
        let data = shared();
        assert_eq!(data["schema"], 1);
        assert_eq!(
            data["domains"]["discord"],
            SERVICES["discordTunnel"]["domain_suffix"]
        );
        assert_eq!(data["telegramNetworks"], SERVICES["telegram"]["ip_cidr"]);
        assert_eq!(data["metaDirect"], DNS["metaDirect"]["domain"]);
        assert_eq!(
            data["youtube"]["blocked"],
            DNS_SOURCE["youtubeCaches"]["domain"]
        );
        let backup = json!("rr4---sn-aj5go5-53.googlevideo.com");
        assert!(data["youtube"]["blocked"]
            .as_array()
            .unwrap()
            .contains(&backup));
        assert!(!data["youtube"]["regionalTcp"]
            .as_array()
            .unwrap()
            .contains(&backup));
        let mut ids = std::collections::BTreeSet::new();
        for rule in data["android"].as_array().unwrap() {
            let id = rule["id"].as_str().unwrap();
            assert!(ids.insert(id) && DOMAINS.contains_key(id), "{id}");
            for other in rule["also"].as_array().into_iter().flatten() {
                assert!(DOMAINS.contains_key(other.as_str().unwrap()));
            }
            assert!(matches!(
                rule["route"].as_str(),
                Some("dpi" | "direct" | "vless")
            ));
            if matches!(id, "telegram" | "youtube") {
                assert_eq!(rule["route"], "dpi");
            }
        }
        assert!(ids.contains("telegram") && ids.contains("youtube"));
        assert!(data.to_string().len() < 128 * 1024);
    }

    #[test]
    fn domain_groups_preserve_order_and_exact_matches() {
        let group = &DOMAINS["rutracker"];
        let source = r#"{"example":{"domain":["first.example","@rutracker","last.example"]}}"#;
        let resolved = rules(source);
        let entries = resolved["example"]["domain"].as_array().unwrap();
        assert_eq!(entries.first().unwrap(), "first.example");
        assert_eq!(entries.last().unwrap(), "last.example");
        assert_eq!(json!(&entries[1..entries.len() - 1]), json!(group));
        assert_eq!(
            expand("^@rutracker"),
            group.iter().map(|d| format!("^{d}")).collect::<Vec<_>>()
        );
    }

    #[test]
    fn bodycam_peers_and_epic_api_precede_generic_routes_only_in_split_profiles() {
        for (id, doc) in documents() {
            let rules = doc["routing"]["rules"].as_array().unwrap();
            let peer = rules
                .iter()
                .position(|r| r["process_name"] == json!(["Bodycam-Win64-Shipping.exe"]));
            let api = rules
                .iter()
                .position(|r| r["domain"] == "api.epicgames.dev");
            if matches!(id, "all-vless" | "all-except-ru-vless") {
                assert!(peer.is_none() && api.is_none(), "{id}");
                continue;
            }
            let peer = peer.unwrap();
            let api = api.unwrap();
            let sniff = rules.iter().position(|r| r["action"] == "sniff").unwrap();
            let voice = rules
                .iter()
                .position(|r| r["port_range"] == SERVICES["voicePorts"]["port_range"])
                .unwrap();
            assert!(peer < sniff && sniff < api && api < voice, "{id}");
            assert_eq!(rules[peer]["network"], "udp");
            assert_eq!(rules[peer]["outbound"], "direct");
            assert_eq!(
                rules[api],
                json!({"domain":"api.epicgames.dev","network":"tcp","port":443,"outbound":"direct"})
            );
        }
    }

    #[test]
    fn portwatch_uses_the_same_exact_https_strategy_in_every_zapret_template() {
        let host = "portwatch-vi.xyz";
        for (id, doc) in documents() {
            let routes: Vec<_> = doc["routing"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| {
                    r["domain"]
                        .as_array()
                        .is_some_and(|ds| ds.iter().any(|d| d == host))
                })
                .collect();
            if !doc["name"].as_str().unwrap().contains("zapret") {
                if id == "blocked" {
                    assert_eq!(routes.len(), 1);
                    assert_eq!(routes[0]["outbound"], "vless");
                } else {
                    assert!(routes.is_empty(), "{id}");
                }
                continue;
            }
            assert_eq!(routes.len(), 2, "{id}");
            assert_eq!(routes[0]["network"], "udp");
            assert_eq!(routes[0]["port"], 443);
            assert_eq!(routes[0]["action"], "reject");
            assert_eq!(routes[1]["network"], "tcp");
            assert_eq!(routes[1]["port"], 443);
            assert_eq!(routes[1]["outbound"], "dpi");
            let sections: Vec<_> = doc["dpiArguments"]
                .as_array()
                .unwrap()
                .split(|a| a == "--new")
                .collect();
            let position = |flag: &str| {
                sections
                    .iter()
                    .position(|s| s.iter().any(|a| a == flag))
                    .unwrap()
            };
            let i = position("--hostlist-domains=^portwatch-vi.xyz");
            assert!(i < position("--ipset=[списки]/cloudflare-ipv4.txt"));
            for flag in [
                "--filter-tcp=443",
                "--dpi-desync=fake,multisplit",
                "--dpi-desync-split-seqovl=480",
                "--dpi-desync-split-pos=1",
                "--dpi-desync-split-seqovl-pattern=[списки]/stun2.bin",
                "--dpi-desync-fake-tls=[списки]/tls_clienthello_max_ru.bin",
            ] {
                assert!(sections[i].iter().any(|a| a == flag), "{id}: {flag}");
            }
        }
    }

    #[test]
    fn instagram_only_overrides_the_static_host_in_mixed_zapret_templates() {
        let exact = &DNS["metaDirect"];
        assert_eq!(
            exact,
            &json!({
                "domain":["static.cdninstagram.com"], "server":"direct-doh", "action":"route"
            })
        );
        for &(id, name, mode) in TEMPLATES {
            let doc = mode.document(name);
            let queries = doc["dns"]["rules"].as_array().unwrap();
            let position = |rule: &Value| queries.iter().position(|v| v == rule);
            match mode {
                Mixed | Discord | Telegram => {
                    let i = position(exact).unwrap();
                    assert!(position(&DNS["ipv4"]).unwrap() < i, "{id}");
                    assert!(i < position(&DNS["meta"]).unwrap(), "{id}");
                }
                // Direct already uses direct-doh. Warp has a broader direct DNS rule.
                Direct => assert_eq!(doc["dns"]["final"], "direct-doh"),
                Warp => assert!(position(&DNS["warpDirect"]).is_some()),
                Blocked | ExceptRu | All => assert!(position(exact).is_none(), "{id}"),
            }
        }
    }

    #[test]
    fn youtube_gv8s_and_backup_use_the_measured_strategy_before_the_general_cache_rule() {
        let file = "youtube-multidisorder.txt";
        let selector = format!("--hostlist=[списки]/{file}");
        let mut matched = 0;
        for (id, doc) in documents() {
            let args = doc["dpiArguments"].as_array().unwrap();
            if !doc["name"].as_str().unwrap().contains("zapret") {
                assert!(doc["lists"].get(file).is_none());
                assert!(!args.iter().any(|a| a == &selector));
                continue;
            }
            matched += 1;
            let sections: Vec<_> = args.split(|arg| arg == "--new").collect();
            let pos = |flag: &str| {
                sections
                    .iter()
                    .position(|section| section.iter().any(|arg| arg == flag))
                    .unwrap()
            };
            let i = pos(&selector);
            assert!(i < pos("--hostlist-domains=googlevideo.com"), "{id}");
            assert_eq!(
                sections[i],
                [
                    "--filter-tcp=443",
                    selector.as_str(),
                    "--dpi-desync=multidisorder",
                    "--dpi-desync-split-pos=1,midsld",
                ]
            );
            let names = doc["lists"][file].as_str().unwrap();
            let expected = (1..=99)
                .map(|n| format!("^rr{n}---sn-hxb54vo-gv8s.googlevideo.com"))
                .chain([
                    "^rr4---sn-aj5go5-53.googlevideo.com".to_owned(),
                    "^rr8---sn-gvnuxaxjvh-3ggl.googlevideo.com".to_owned(),
                ]);
            assert!(names.lines().eq(expected), "{id}");
        }
        assert_eq!(matched, 5);
    }

    #[test]
    fn youtube_caches_keep_the_syn_window_with_or_without_a_cached_hostname() {
        check_youtube_window("rr4---sn-aj5go5-53.googlevideo.com", "173.194.151.68");
        check_youtube_window("rr1---sn-aj5goc-5j.googlevideo.com", "173.194.164.209");
        check_youtube_window("r4---sn-aj5goc-5j.googlevideo.com", "173.194.164.212");
        check_youtube_window("rr4---sn-4g5lzns7.googlevideo.com", "173.194.18.73");
        check_youtube_window("r3---sn-aj5go5-5i.googlevideo.com", "173.194.160.163");
        check_youtube_window("rr2---sn-aj5go5-5i.googlevideo.com", "173.194.160.162");
        check_youtube_window("r1---sn-aj5goc-5j.googlevideo.com", "173.194.164.209");
        check_youtube_window("rr2---sn-u14g55-cj.googlevideo.com", "74.125.99.18");
    }

    fn check_youtube_window(name: &str, ip: &str) {
        let host = format!("--hostlist-domains=^{name}");
        let host = host.as_str();
        let mut matched = 0;
        for (id, doc) in documents() {
            let args = doc["dpiArguments"].as_array().unwrap();
            if !doc["name"].as_str().unwrap().contains("zapret") {
                assert!(!args.iter().any(|a| a == host), "{id}");
                continue;
            }
            matched += 1;
            let sections: Vec<_> = args.split(|arg| arg == "--new").collect();
            let position = |flag: &str| {
                sections
                    .iter()
                    .position(|s| s.iter().any(|a| a == flag))
                    .unwrap()
            };
            let cached = position(host);
            let generic = position("--hostlist=[списки]/youtube-multidisorder.txt");
            // Before SNI is available, a cold lookup falls through to the
            // existing IP-only ramp. A cache hit must not stop at plain MD.
            let cold = sections
                .iter()
                .position(|section| {
                    section.iter().any(|a| {
                        a.as_str()
                            .and_then(|v| v.strip_prefix("--ipset-ip="))
                            .is_some_and(|ips| ips.split(',').any(|addr| addr == ip))
                    })
                })
                .unwrap();
            assert!(cached < generic && generic < cold, "{id}");
            assert_eq!(
                sections[cached],
                [
                    "--filter-tcp=443",
                    &format!("--ipset-ip={ip}/32"),
                    host,
                    "--dpi-desync=multidisorder",
                    "--dpi-desync-split-pos=1,midsld",
                    "--wssize-ramp",
                ],
                "{id}"
            );
            assert!(sections[cold].iter().any(|a| a == "--wssize-ramp"), "{id}");
            assert!(
                !sections[cold]
                    .iter()
                    .any(|a| a.as_str().unwrap().starts_with("--hostlist")),
                "{id}"
            );
        }
        assert_eq!(matched, 5);
    }

    #[test]
    fn youtube_startup_policy_only_applies_with_zapret() {
        let names = &DNS["youtubeRegionalTcp"]["domain"];
        let named = [
            "www.youtube.com",
            "rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com",
            "rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com",
        ]
        .map(|host| {
            json!({"network":"tcp", "port":443, "protocol":"tls",
                   "domain":host, "override_address":host, "outbound":"dpi"})
        });
        assert_eq!(
            names,
            &json!([
                "rr1---sn-hxb54vo-3gg6.googlevideo.com",
                "rr2---sn-hxb54vo-3gg6.googlevideo.com",
                "rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com",
                "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com",
                "rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com",
                "rr4---sn-aj5go5-53.googlevideo.com",
            ])
        );
        let mut matched = 0;
        for (id, doc) in documents() {
            let rules = doc["routing"]["rules"].as_array().unwrap();
            let dns = doc["dns"]["rules"].as_array().unwrap();
            let tcp = rules.iter().position(|r| r["domain"] == *names);
            let resolution = dns
                .iter()
                .position(|r| r["domain"] == *names && r["server"] == "direct-doh");
            for rule in rules.iter().chain(dns) {
                if rule["action"] == "reject" || rule["rcode"] == "NXDOMAIN" {
                    assert!(!rule.to_string().contains("8ph2xajvh"), "{id}");
                    assert!(!rule.to_string().contains("gvnuxaxjvh-3ggl"), "{id}");
                }
            }
            let probes = rules.iter().position(|r| {
                r["action"] == "reject"
                    && r["domain"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|h| h == "rr5---sn-aj5go5-5i.c.youtube.com"))
            });
            let overrides: Vec<_> = rules
                .iter()
                .filter(|rule| {
                    rule["override_address"].as_str().is_some_and(|host| {
                        host == "www.youtube.com" || host.ends_with(".googlevideo.com")
                    })
                })
                .cloned()
                .collect();
            if doc["youtubeStartupRetry"] != true {
                assert!(tcp.is_none() && resolution.is_none(), "{id}");
                assert!(overrides.is_empty(), "{id}");
                assert!(probes.is_none(), "{id}");
                assert!(!dns.contains(&DNS["youtubeProbes"]), "{id}");
                continue;
            }
            matched += 1;
            let tcp = tcp.unwrap();
            let resolution = resolution.unwrap();
            let probes = probes.unwrap();
            assert!(probes < tcp);
            for i in [probes, probes + 1] {
                assert_eq!(rules[i]["action"], "reject");
                assert_eq!(rules[i]["port"], 443);
                assert_eq!(rules[i]["no_drop"], true);
                assert!(rules[i].get("network").is_none());
            }
            let blocked = rules[probes]["domain"].as_array().unwrap();
            let media = rules[probes + 1]["domain"].as_array().unwrap();
            let unique: std::collections::BTreeSet<_> =
                media.iter().map(|name| name.as_str().unwrap()).collect();
            assert_eq!(media.len(), 36);
            assert_eq!(unique.len(), media.len(), "{id}: duplicate YouTube cache");
            assert_eq!(media, DNS["youtubeCaches"]["domain"].as_array().unwrap());
            assert_eq!(blocked.len(), 37);
            let backup = "rr4---sn-aj5go5-53.googlevideo.com";
            assert!(!unique.contains(backup), "{id}");
            assert!(blocked.contains(&json!("rr4---sn-aj5go5-53.c.youtube.com")));
            assert_eq!(rules[tcp + 1]["domain"], json!([backup]), "{id}");
            assert_eq!(rules[tcp + 1]["port"], 443);
            assert_eq!(
                dns[resolution - 1]["query_type"],
                json!(["AAAA", "HTTPS", "SVCB"])
            );
            for name in media {
                let probe = name
                    .as_str()
                    .unwrap()
                    .replace(".googlevideo.com", ".c.youtube.com");
                assert!(blocked.contains(&json!(probe)));
            }
            for prefix in [
                "rr3---sn-aj5go5-53",
                "rr5---sn-aj5go5-53",
                "rr3---sn-5goeen7y",
                "rr3---sn-5go7yner",
                "rr4---sn-5go7yner",
                "rr4---sn-aj5goc-5j",
                "rr3---sn-aj5go5-5p",
                "r1---sn-5goeen7y",
                "rr1---sn-5goeen7y",
                "r2---sn-aj5goc-5j",
                "r3---sn-5go7yner",
                "rr5---sn-aj5go5-5p",
            ] {
                assert!(media.contains(&json!(format!("{prefix}.googlevideo.com"))));
            }
            assert!(!unique.contains("rr5---sn-5goeen7y.googlevideo.com"));
            assert_eq!(overrides, named, "{id}");
            assert_eq!(rules[tcp - named.len()..tcp], named, "{id}");
            assert!(dns.contains(&DNS["youtubeCaches"]));
            assert!(dns.contains(&DNS["youtubeProbes"]));
            assert_eq!(DNS["youtubeProbes"]["rcode"], "NXDOMAIN");
            assert_eq!(DNS["youtubeProbes"]["domain"], rules[probes]["domain"]);
            assert!(blocked.contains(&json!("r1---sn-aj5go5-5i.c.youtube.com")));
            assert_eq!(rules[tcp]["outbound"], "dpi");
            assert_eq!(rules[tcp]["network"], "tcp");
            assert_eq!(rules[tcp]["port"], 443);
            let mask = &DNS["youtubeRegionalTcp"]["domain_regex"];
            assert_eq!(rules[tcp]["domain_regex"], *mask);
            assert_eq!(rules[tcp + 1]["domain_regex"], *mask);
            assert_eq!(rules[tcp + 1]["network"], "udp");
            assert_eq!(rules[tcp + 1]["action"], "reject");
            assert_eq!(dns[resolution]["domain_regex"], *mask);
            assert_eq!(dns[resolution - 1]["domain_regex"], *mask);
            assert!(dns[..resolution]
                .iter()
                .any(|r| r["domain"] == *names && r["rcode"] == "NOERROR"));
            assert!(!dns.contains(&DNS["youtubeGroups"]), "{id}");
            assert!(rules.iter().all(|r| r["domain_regex"] != *mask
                || r["action"] != "reject"
                || r["network"] == "udp"));
        }
        assert_eq!(matched, 5);
    }

    #[test]
    fn published_documents_contain_only_expanded_rules() {
        for (id, doc) in documents() {
            for key in ["routing", "dns", "dpiArguments"] {
                assert!(
                    !doc[key].to_string().contains('@'),
                    "{id}: unresolved reference in {key}"
                );
            }
            for text in doc["lists"].as_object().unwrap().values() {
                assert!(
                    !text.as_str().unwrap().contains('\r'),
                    "{id}: Windows line endings"
                );
            }
        }
    }
}
