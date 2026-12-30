use anyhow::{Context, Result};
#[cfg(any(windows, test))]
use serde_json::json;
use serde_json::Value;
use std::path::Path;

pub(crate) fn builtin(path: &Path) -> Result<Value> {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix(".json"))
        .and_then(v2dpi_profile::bundled::profile)
        .context("Этот профиль не поддерживается в Windows")
}

#[cfg(any(windows, test))]
pub(crate) fn sing_config(
    profile: &Value,
    xray_port: u16,
    broker_port: u16,
    dns_port: u16,
) -> Result<Value> {
    let mut route = profile["routing"].clone();
    route["auto_detect_interface"] = json!(true);
    let rules = route["rules"].as_array_mut().context("routing.rules")?;
    rules.retain(|r| r["inbound"] != "system-dns");
    let mut dns = profile["dns"].clone();
    if xray_port == 0 {
        v2dpi_profile::dns::without_vless(&mut dns);
    }
    v2dpi_profile::dns::set_local_dns_port(
        dns["servers"].as_array_mut().context("dns.servers")?,
        dns_port,
    );
    // Windows applies interface DNS and removes the adapter routes with Wintun.
    // Both families enter the TUN so the profile's IPv6 rejection is effective.
    Ok(json!({
        "log":{"level":"info"},
        "inbounds":[{"type":"tun","tag":"tun","interface_name":"V2DPI",
            "address":["172.30.253.1/30","fd25:2d:91::1/126"], "mtu":1500,
            "auto_route":true,"strict_route":true,"stack":"system"}],
        "outbounds":[{"type":"direct","tag":"direct"},{"type":"socks","tag":"dpi","server":"127.0.0.1","server_port":broker_port,"version":"5"}, v2dpi_profile::transport::outbound("vless",xray_port),v2dpi_profile::transport::outbound("warp",0),v2dpi_profile::transport::outbound("telegram-ws",0)],
        "dns":dns, "route":route
    }))
}

#[cfg(any(windows, test))]
pub(crate) fn engine_profile(profile: &Value) -> Result<Value> {
    let mut effective = profile.clone();
    let site: Vec<String> = serde_json::from_value(profile["dpiArguments"].clone())?;
    effective["dpiArguments"] = json!(v2dpi_profile::transport::dpi_arguments(
        &profile["routing"],
        &profile["dns"],
        profile["telegramWsFallback"].as_str(),
        &site
    ));
    Ok(effective)
}

#[cfg(any(windows, test))]
pub(crate) fn winws_args(profile: &Value, interface: u32) -> Result<Vec<String>> {
    // Capture only physical sockets opened by the SOCKS broker. Other apps,
    // direct outbounds and VLESS connections keep their original packets.
    let filter = format!(
        "--wf-raw=ip and !impostor and !loopback and ifIdx == {interface} and ((outbound and ((tcp and tcp.SrcPort >= 41000 and tcp.SrcPort <= 42023) or (udp and udp.SrcPort >= 41000 and udp.SrcPort <= 42023))) or (inbound and ((tcp and tcp.DstPort >= 41000 and tcp.DstPort <= 42023) or (udp and udp.DstPort >= 41000 and udp.DstPort <= 42023))))"
    );
    winws_with_filter(profile, filter)
}

#[cfg(any(windows, test))]
pub(crate) fn trial_winws_args(
    profile: &Value,
    interface: u32,
    local: std::net::SocketAddrV4,
    remote: std::net::SocketAddrV4,
) -> Result<Vec<String>> {
    let (src, sport, dst, dport) = (local.ip(), local.port(), remote.ip(), remote.port());
    anyhow::ensure!(
        !(41000..=42023).contains(&sport),
        "Тестовый порт занят основным брокером"
    );
    let filter = format!("--wf-raw=ip and tcp and !impostor and !loopback and ifIdx == {interface} and ((outbound and ip.SrcAddr == {src} and tcp.SrcPort == {sport} and ip.DstAddr == {dst} and tcp.DstPort == {dport}) or (inbound and ip.SrcAddr == {dst} and tcp.SrcPort == {dport} and ip.DstAddr == {src} and tcp.DstPort == {sport}))");
    winws_with_filter(profile, filter)
}

#[cfg(any(windows, test))]
fn winws_with_filter(profile: &Value, filter: String) -> Result<Vec<String>> {
    let strategy = profile["dpiArguments"].as_array().context("dpiArguments")?;
    if strategy.is_empty()
        || strategy
            .split(|arg| arg == "--new")
            .all(|section| section.iter().any(|arg| arg == "--skip"))
    {
        return Ok(vec![]);
    }
    let mut args = vec![filter];
    for arg in strategy {
        args.push(
            arg.as_str()
                .context("dpiArguments[]")?
                .replace("[списки]/", "lists/"),
        );
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::path::PathBuf;

    const PROFILES: [&str; 8] = [
        "direct-zapret.json",
        "warp-zapret.json",
        "blocked.json",
        "all-vless.json",
        "discord-vless.json",
        "telegram-ws.json",
        "youtube-3ggl-direct.json",
        "all-except-ru-vless.json",
    ];

    #[test]
    fn shared_google_routes_depend_on_server_selection_not_connectivity() {
        use crate::ServerRoute;
        let saved = builtin(Path::new("youtube-3ggl-direct.json"))
            .unwrap()
            .to_string();
        let serverless = ServerRoute::WithoutServer
            .connection_profile(&saved, true)
            .unwrap();
        let doc = crate::validation::parse(&serverless).unwrap();
        let config = sing_config(&doc, 0, 49222, 49223).unwrap();
        let routes = config["route"]["rules"].to_string();
        assert!(routes.contains("gemini.google.com") && routes.contains("ecs.office.com"));
        assert!(!routes.contains("accounts.google.com") && !routes.contains("www.googleapis.com"));
        assert_eq!(config["outbounds"][2]["type"], "block");
        assert_eq!(
            ServerRoute::WithoutServer
                .connection_profile(&saved, false)
                .unwrap(),
            saved
        );
        for selected in [
            ServerRoute::Single("offline".into()),
            ServerRoute::Priority(vec!["offline".into(), "backup".into()]),
        ] {
            assert_eq!(selected.connection_profile(&saved, true).unwrap(), saved);
        }
    }

    #[test]
    fn trial_filter_only_matches_the_reserved_tcp_connection_in_both_directions() {
        let p = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let local = "192.0.2.10:59888".parse().unwrap();
        let target = "198.51.100.8:443".parse().unwrap();
        let args = trial_winws_args(&p, 9, local, target).unwrap();
        assert!(args[0].contains("ifIdx == 9"));
        assert!(args[0].contains("outbound and ip.SrcAddr == 192.0.2.10 and tcp.SrcPort == 59888 and ip.DstAddr == 198.51.100.8 and tcp.DstPort == 443"));
        assert!(args[0].contains("inbound and ip.SrcAddr == 198.51.100.8 and tcp.SrcPort == 443 and ip.DstAddr == 192.0.2.10 and tcp.DstPort == 59888"));
        assert!(!args[0].contains("udp") && !args[0].contains(">="));
        assert!(trial_winws_args(&p, 9, "192.0.2.10:41000".parse().unwrap(), target).is_err());
    }

    #[test]
    fn profiles_use_native_windows_outbounds_and_dns() {
        for name in PROFILES {
            let profile = builtin(Path::new(name)).unwrap();
            crate::validate_profile(&profile.to_string()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let config = sing_config(&profile, 49880, 49222, 49223).unwrap();
            assert!(config["inbounds"][0].get("route_exclude_address").is_none());
            assert_eq!(config["outbounds"][2]["server_port"], 49880);
            assert_eq!(config["dns"]["servers"][0]["server_port"], 49223);
            assert_eq!(config["route"]["final"], profile["routing"]["final"]);
            assert_eq!(config["outbounds"][1]["server_port"], 49222);
            let args = winws_args(&engine_profile(&profile).unwrap(), 17).unwrap();
            assert_eq!(
                args.is_empty(),
                matches!(
                    name,
                    "blocked.json" | "all-vless.json" | "all-except-ru-vless.json"
                )
            );
            assert!(!args.join(" ").contains("[списки]"));
        }
    }

    // The catalog owns the list. Validate its scope, uniqueness and agreement
    // between DNS, TCP and UDP without copying hostnames into the app sources.
    fn cache_hosts(value: &Value, suffix: &str) -> bool {
        let Some(hosts) = value.as_array() else {
            return false;
        };
        let mut unique = std::collections::HashSet::new();
        !hosts.is_empty()
            && hosts.iter().all(|host| {
                let Some(name) = host.as_str().and_then(|h| h.strip_suffix(suffix)) else {
                    return false;
                };
                let Some((number, edge)) = name
                    .strip_prefix("rr")
                    .or_else(|| name.strip_prefix('r'))
                    .and_then(|s| s.split_once("---sn-"))
                else {
                    return false;
                };
                !number.is_empty()
                    && number.bytes().all(|c| c.is_ascii_digit())
                    && !edge.is_empty()
                    && edge
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                    && unique.insert(name)
            })
    }

    // Neither the cache exclusions nor the regional TCP exceptions apply
    // to the tunnel-only template. Check the exact rules before comparing.
    fn base_without_direct_cache_rules() -> Value {
        let mut base = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let hosts = base["dns"]["rules"][0]["domain"].clone();
        let tcp = base["dns"]["rules"][2]["domain"].clone();
        let regional = base["dns"]["rules"][2]["domain_regex"].clone();
        assert_eq!(
            regional,
            json!([r"^rr[0-9]{1,2}---sn-(gvnuxaxjvh-3gg[6lz]|hxb54vo-3gg6)\.googlevideo\.com$"])
        );
        let named = |host: &str| {
            (
                "routing",
                json!({"domain": host, "network": "tcp", "port": 443, "protocol": "tls",
                       "override_address": host, "outbound": "dpi"}),
            )
        };
        assert!(cache_hosts(&hosts, ".googlevideo.com"));
        assert!(cache_hosts(&tcp, ".googlevideo.com"));
        assert!(tcp
            .as_array()
            .unwrap()
            .iter()
            .all(|h| !hosts.as_array().unwrap().contains(h)));
        let mut probes: Vec<_> = hosts
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                h.as_str()
                    .unwrap()
                    .replace(".googlevideo.com", ".c.youtube.com")
            })
            .collect();
        // The extra TCP backup must keep its discovery probe disabled.
        let backup = "rr4---sn-aj5go5-53.googlevideo.com";
        assert!(tcp.as_array().unwrap().contains(&json!(backup)));
        let probe = backup.replace(".googlevideo.com", ".c.youtube.com");
        let index = base["dns"]["rules"][1]["domain"]
            .as_array()
            .unwrap()
            .iter()
            .position(|host| host == &probe)
            .unwrap();
        probes.insert(index, probe);
        assert_eq!(
            base["dns"]["rules"].as_array_mut().unwrap().remove(1),
            json!({"domain": probes, "action": "predefined", "rcode": "NXDOMAIN"})
        );
        for (section, expected) in [
            (
                "routing",
                json!({"domain": probes, "port":443, "action":"reject", "no_drop":true}),
            ),
            (
                "dns",
                json!({"domain": tcp, "domain_regex": regional, "action": "predefined", "rcode": "NOERROR",
                       "query_type": ["AAAA", "HTTPS", "SVCB"]}),
            ),
            (
                "dns",
                json!({"domain": tcp, "domain_regex": regional, "action": "route", "server": "direct-doh"}),
            ),
            named("www.youtube.com"),
            named("rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com"),
            named("rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com"),
            (
                "routing",
                json!({"domain": tcp, "domain_regex": regional, "network": "tcp", "port": 443, "outbound": "dpi"}),
            ),
            (
                "dns",
                json!({"domain": hosts, "action": "predefined", "rcode": "NXDOMAIN"}),
            ),
            (
                "routing",
                json!({"domain": hosts, "port": 443, "action": "reject", "no_drop": true}),
            ),
        ] {
            let rules = base[section]["rules"].as_array_mut().unwrap();
            let index = rules
                .iter()
                .position(|rule| *rule == expected)
                .unwrap_or_else(|| {
                    panic!("missing direct YouTube cache rule in {section}: {expected}")
                });
            rules.remove(index);
        }
        base
    }

    // Mixed zapret profiles have one exact exception before Meta DNS. The
    // tunnel-only profile still resolves all of Instagram through Meta DNS.
    fn remove_static_dns_exception(rules: &mut Vec<Value>) {
        let meta = rules
            .iter()
            .position(|r| r["server"] == "meta-vless")
            .expect("Meta DNS rule");
        assert!(meta > 0);
        let exact =
            json!({"action":"route","domain":["static.cdninstagram.com"],"server":"direct-doh"});
        assert_eq!(rules.remove(meta - 1), exact);
        assert!(!rules.contains(&exact));
    }

    fn discord_process(rule: &Value) -> bool {
        rule["process_name"]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name == "Discord.exe"))
    }

    #[test]
    fn zapret_profiles_share_strategies_and_ordered_site_rules() {
        let base = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let shared_routes = |profile: &Value, discord_override: bool| {
            profile["routing"]["rules"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|rule| {
                    rule["outbound"] != "vless"
                        && rule["outbound"] != "telegram-ws"
                        && !(discord_override && discord_process(rule))
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut direct_dns = base["dns"]["rules"].as_array().unwrap().clone();
        remove_static_dns_exception(&mut direct_dns);
        let meta = direct_dns
            .iter()
            .position(|r| r["server"] == "meta-vless")
            .unwrap();
        direct_dns.remove(meta);
        for (id, profile) in v2dpi_profile::bundled::documents() {
            let name = profile["name"].as_str().unwrap();
            if !name.to_lowercase().contains("zapret") {
                continue;
            }
            for key in ["dpiArguments", "lists", "fastRetry", "youtubeStartupRetry"] {
                assert_eq!(profile[key], base[key], "{name}: {key}");
            }
            match id {
                "direct-zapret" | "warp-zapret" => {
                    let mut rules = profile["dns"]["rules"].as_array().unwrap().clone();
                    if id == "warp-zapret" {
                        let warp_direct = rules.pop().unwrap();
                        assert_eq!(warp_direct["server"], "direct-doh");
                        assert!(warp_direct["domain_suffix"]
                            .as_array()
                            .unwrap()
                            .contains(&json!("steampowered.com")));
                    }
                    assert_eq!(rules, direct_dns, "{name}: DNS");
                }
                _ => assert_eq!(profile["dns"], base["dns"], "{name}: DNS"),
            }
            let discord_override = id == "discord-vless";
            assert_eq!(
                shared_routes(&profile, discord_override),
                shared_routes(&base, discord_override),
                "{name}: routes"
            );
        }
    }

    #[test]
    fn media_exceptions_precede_general_cdn_routes() {
        let base = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let args = base["dpiArguments"].as_array().unwrap();
        let media = args
            .split(|arg| arg == "--new")
            .find(|section| {
                section.iter().any(|arg| {
                    arg.as_str().is_some_and(|s| {
                        s.starts_with("--hostlist-domains=") && s.contains("twimg.com")
                    })
                })
            })
            .unwrap();
        assert!(media.contains(&json!("--filter-tcp=443")));
        assert!(media.contains(&json!(
            "--hostlist-domains=^pbs.twimg.com,^video.twimg.com,soundcloud.com,sndcdn.com,soundcloud.cloud"
        )));
        assert!(media.contains(&json!("--dpi-desync=multisplit")));
        let soundcloud: Vec<_> = args
            .split(|arg| arg == "--new")
            .filter(|section| {
                section.iter().any(|arg| {
                    arg.as_str().is_some_and(|s| {
                        s.starts_with("--hostlist-domains=")
                            && s.ends_with(",soundcloud.com,sndcdn.com,soundcloud.cloud")
                    })
                })
            })
            .collect();
        assert_eq!(soundcloud.len(), 2);
        assert_eq!(soundcloud[0], media);
        assert!(soundcloud[1].contains(&json!("--filter-udp=443")));
        assert!(soundcloud[1].contains(&json!("--filter-l7=quic")));
        assert!(soundcloud[1].contains(&json!("--dpi-desync=fake")));
        assert!(args.contains(&json!("--hostlist-domains=trycloudflare.com,^t3.codes")));
        let routes = base["routing"]["rules"].as_array().unwrap();
        let general = routes
            .iter()
            .position(|r| {
                r["domain_suffix"]
                    .as_array()
                    .is_some_and(|domains| domains.contains(&json!("twimg.com")))
            })
            .unwrap();
        for rule in [
            json!({"domain":"video.twimg.com", "network":"udp", "port":443, "action":"reject", "no_drop":true}),
            json!({"domain":"video.twimg.com", "network":"tcp", "port":443, "outbound":"dpi", "override_address":"video.twimg.com"}),
        ] {
            assert!(routes[..general].contains(&rule));
        }
        let quic = routes
            .iter()
            .position(|r| r["domain_suffix"] == json!(["googlevideo.com"]) && r["network"] == "udp")
            .unwrap();
        let exclusions = &base["dns"]["rules"][0]["domain"];
        assert!(routes[..quic].iter().any(|r| r["domain"] == *exclusions
            && r["action"] == "reject"
            && r.get("network").is_none()));
    }

    #[test]
    fn cloudfront_rules_follow_site_exceptions_and_match_the_engine_list() {
        let profile = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let ranges = include_str!("../../../resources/cloudfront-ipv4.txt")
            .lines()
            .collect::<Vec<_>>();
        let list = profile["lists"]["cloudfront-ipv4.txt"].as_str().unwrap();
        assert_eq!(list.lines().collect::<Vec<_>>(), ranges);
        let rules = profile["routing"]["rules"].as_array().unwrap();
        let (sites, cdn) = rules.split_at(rules.len() - 2);
        assert!(sites.iter().any(|r| r["domain"]
            .as_array()
            .is_some_and(|d| d.contains(&json!("portwatch-vi.xyz")))
            && r["network"] == "tcp"
            && r["port"] == 443
            && r["outbound"] == "dpi"));
        assert_eq!(
            cdn,
            [
                json!({"ip_cidr": ranges, "network": "udp", "port": 443, "outbound": "dpi"}),
                json!({"ip_cidr": ranges, "network": "tcp", "port": [80, 443], "outbound": "dpi"}),
            ]
        );
        let args = winws_args(&profile, 17).unwrap();
        for (filter, strategy) in [
            ("--filter-tcp=443", "--dpi-desync-repeats=12"),
            ("--filter-udp=443", "--filter-l7=quic"),
            ("--filter-tcp=80", "--dpi-desync=hostfakesplit"),
        ] {
            assert!(
                args.split(|arg| arg == "--new").any(|section| {
                    [filter, "--ipset=lists/cloudfront-ipv4.txt", strategy]
                        .iter()
                        .all(|flag| section.iter().any(|arg| arg == flag))
                }),
                "{filter}"
            );
        }
    }

    #[test]
    fn blocked_keeps_base_policy_and_replaces_each_dpi_route() {
        let mut base = base_without_direct_cache_rules();
        let blocked = builtin(Path::new("blocked.json")).unwrap();
        // The VLESS-only profile keeps its TCP fallback for YouTube and uses
        // the general YouTube route for cache probes.
        let rules = base["routing"]["rules"].as_array_mut().unwrap();
        // Steam's explicit direct route is shared by the zapret family.
        let steam = rules
            .iter()
            .position(|r| {
                r["domain_suffix"]
                    .as_array()
                    .is_some_and(|domains| domains.contains(&json!("steampowered.com")))
            })
            .unwrap();
        rules.remove(steam);
        // Only zapret profiles match SoundCloud by name outside CloudFront.
        let soundcloud = rules
            .iter()
            .position(|r| {
                *r == json!({
                    "domain_suffix": ["soundcloud.com", "sndcdn.com", "soundcloud.cloud"],
                    "port": 443, "outbound": "dpi"
                })
            })
            .expect("SoundCloud HTTPS and QUIC route");
        rules.remove(soundcloud);
        // The tunnel-only template still targets just the account host on 443.
        let http = rules
            .iter()
            .position(|r| {
                *r == json!({
                    "domain": ["yr2.c.lencr.org", "ye2.c.lencr.org", "ye1.c.lencr.org", "yr1.c.lencr.org"],
                    "domain_suffix": "protonvpn.com",
                    "network": "tcp", "port": 80, "outbound": "dpi"
                })
            })
            .expect("Proton HTTP redirects and certificate revocation");
        rules.remove(http);
        // The tunnel carries both PortWatch transports. With zapret only
        // HTTPS is processed, and the UDP/443 rejection enforces TCP.
        let web = rules
            .iter()
            .position(|r| r["domain_suffix"] == "protonvpn.com")
            .unwrap();
        rules.insert(
            web,
            json!({"domain":["portwatch-vi.xyz"], "outbound":"vless"}),
        );
        for rule in rules
            .iter_mut()
            .filter(|r| r["domain_suffix"] == "protonvpn.com")
        {
            assert_eq!(rule["port"], 443);
            rule.as_object_mut().unwrap().remove("domain_suffix");
            let names = rule["domain"].as_array_mut().unwrap();
            names.retain(|d| d != "portwatch-vi.xyz" && d != "t3.codes");
            names.push(json!("account.protonvpn.com"));
        }
        assert!(!rules.iter().any(|rule| rule["override_address"]
            .as_str()
            .is_some_and(|host| host.ends_with(".googlevideo.com"))));
        rules.retain(|rule| rule["domain"] != "video.twimg.com");
        for rule in rules {
            if *rule
                == json!({"domain_suffix":["googlevideo.com"], "network":"udp", "port":443, "outbound":"dpi"})
            {
                rule.as_object_mut().unwrap().remove("outbound");
                rule["action"] = json!("reject");
                rule["no_drop"] = json!(true);
            } else if rule["action"] == "reject"
                && rule["domain_regex"].as_array().is_some_and(|patterns| {
                    patterns
                        .iter()
                        .any(|p| p.as_str().is_some_and(|s| s.contains("googlevideo")))
                })
            {
                assert_eq!(rule["network"], "udp");
                assert_eq!(
                    rule.as_object_mut().unwrap().remove("domain"),
                    Some(json!(["rr4---sn-aj5go5-53.googlevideo.com"]))
                );
                rule["network"] = json!("tcp");
                rule["domain_regex"] =
                    v2dpi_profile::bundled::dns_rules()["youtubeGroups"]["domain_regex"].clone();
            } else if rule["outbound"] == "dpi" {
                rule["outbound"] = json!("vless");
                // These destinations are interpreted by the local DPI broker.
                rule.as_object_mut().unwrap().remove("override_address");
            }
        }
        assert_eq!(blocked["routing"], base["routing"]);
        remove_static_dns_exception(base["dns"]["rules"].as_array_mut().unwrap());
        // The tunnel-only template retains its independent resolver policy.
        base["dns"]["rules"].as_array_mut().unwrap().insert(
            0,
            v2dpi_profile::bundled::dns_rules()["youtubeGroups"].clone(),
        );
        assert_eq!(blocked["dns"], base["dns"]);
        assert_eq!(blocked["fastRetry"], base["fastRetry"]);
        assert!(winws_args(&blocked, 17).unwrap().is_empty());
        assert_ne!(blocked["youtubeStartupRetry"], true);
    }

    #[test]
    fn discord_dynamic_udp_uses_a_process_route_and_a_protocol_scoped_strategy() {
        let profile = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let config = sing_config(&profile, 49880, 49222, 49223).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();
        let (position, discord) = rules
            .iter()
            .enumerate()
            .find(|(_, rule)| {
                rule["process_name"]
                    .as_array()
                    .is_some_and(|names| names.iter().any(|name| name == "Discord.exe"))
            })
            .unwrap();
        assert_eq!(discord["network"], "udp");
        assert_eq!(discord["outbound"], "dpi");
        assert!(discord.get("port").is_none() && discord.get("port_range").is_none());
        assert!(rules[..position]
            .iter()
            .any(|rule| rule["ip_is_private"] == true && rule["outbound"] == "direct"));

        let args = winws_args(&profile, 17).unwrap();
        let strategy = args
            .split(|arg| arg == "--new")
            .find(|section| section.iter().any(|arg| arg == "--filter-udp=*"))
            .unwrap();
        assert!(strategy.iter().any(|arg| arg == "--filter-l7=discord,stun"));
    }

    #[test]
    fn telegram_variant_preserves_the_base_rules_and_uses_vless_on_failure() {
        let base = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let mut variant = builtin(Path::new("telegram-ws.json")).unwrap();
        assert_eq!(
            variant["name"],
            "Заблокированное + zapret · Telegram через WS"
        );
        variant["name"] = base["name"].clone();
        let fallback = variant
            .as_object_mut()
            .unwrap()
            .remove("telegramWsFallback")
            .unwrap();
        assert_eq!(fallback, "vless");
        let routes = variant["routing"]["rules"].as_array_mut().unwrap();
        let index = routes
            .iter()
            .position(|r| r["outbound"] == "telegram-ws")
            .unwrap();
        let ws = routes.remove(index);
        assert_eq!(ws["network"], "tcp");
        assert_eq!(ws["port"], json!([80, 443, 5222]));
        assert_eq!(ws["ip_cidr"], routes[index]["ip_cidr"]);
        assert_eq!(routes[index]["outbound"], "vless");
        assert_eq!(variant, base);
    }

    #[test]
    fn discord_vless_variant_keeps_the_rest_of_the_base_policy() {
        let mut base = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let mut variant = builtin(Path::new("discord-vless.json")).unwrap();
        assert_ne!(base["name"], variant["name"]);
        variant["name"] = base["name"].clone();
        let rules = variant["routing"]["rules"].as_array_mut().unwrap();
        let process_index = rules.iter().position(discord_process).unwrap();
        let process = rules.remove(process_index);
        assert!(rules[..process_index]
            .iter()
            .any(|r| r["ip_is_private"] == true));
        assert_eq!(process["outbound"], "vless");
        assert_eq!(process["network"], json!(["tcp", "udp"]));
        let domains = rules.remove(
            rules
                .iter()
                .position(|r| {
                    r["domain_suffix"]
                        .as_array()
                        .is_some_and(|domains| domains.contains(&json!("discord.media")))
                        && r["outbound"] == "vless"
                })
                .unwrap(),
        );
        assert!(domains["domain_suffix"]
            .as_array()
            .unwrap()
            .contains(&json!("discord.gg")));

        let base_rules = base["routing"]["rules"].as_array_mut().unwrap();
        let index = base_rules.iter().position(discord_process).unwrap();
        assert_eq!(
            base_rules.remove(index)["process_name"],
            process["process_name"]
        );
        assert_eq!(variant, base);
    }

    #[test]
    fn managed_dns_port_respects_other_dial_options_and_explicit_ports() {
        let mut policy = builtin(Path::new("all-vless.json")).unwrap();
        let server = &mut policy["dns"]["servers"][0];
        server["domain_resolver"] = json!("meta-vless");
        let config = sing_config(&policy, 49880, 49222, 49223).unwrap();
        assert_eq!(config["dns"]["servers"][0]["server_port"], 49223);
        policy["dns"]["servers"][0]["server_port"] = json!(5353);
        let config = sing_config(&policy, 49880, 49222, 49223).unwrap();
        assert_eq!(config["dns"]["servers"][0]["server_port"], 5353);
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires packaged sing-box; checks startup configuration without opening a tunnel"]
    fn packaged_engines_without_optional_servers() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use std::{
            io::Write,
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        use v2dpi_profile::{transport, wireguard};

        let package = PathBuf::from(std::env::var_os("V2DPI_PACKAGE_DIR").unwrap());
        let conf = format!(
            "[Interface]\nPrivateKey={}\nAddress=10.2.0.2/32\n[Peer]\nPublicKey={}\nAllowedIPs=0.0.0.0/0\nEndpoint=192.0.2.9:51820",
            STANDARD.encode([1;32]), STANDARD.encode([2;32])
        );
        for (exit, vless_port) in [
            ("direct", 0),
            ("vless", 49957),
            ("wireguard-warp", 0),
            ("wireguard-vless", 0),
        ] {
            let mut profile = builtin(Path::new("direct-zapret.json")).unwrap();
            profile["routing"]["final"] = json!(exit);
            let mut cfg = sing_config(&profile, vless_port, 49222, 49223).unwrap();
            if exit.starts_with("wireguard-") {
                cfg["outbounds"][3] = transport::outbound("warp", 49958);
                assert!(wireguard::configure(&mut cfg, None).is_err());
                wireguard::configure(&mut cfg, Some(&conf)).unwrap();
                assert_eq!(cfg["endpoints"][0]["tag"], exit);
            } else {
                wireguard::configure(&mut cfg, None).unwrap();
                assert!(cfg.get("endpoints").is_none());
            }
            assert_eq!(cfg["outbounds"][2]["type"] == "block", vless_port == 0);
            let mut child = Command::new(package.join("network/sing-box.exe"))
                .args(["check", "-c", "stdin"])
                .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(&serde_json::to_vec(&cfg).unwrap())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{exit}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires packaged Windows binaries; validates configurations without changing network state"]
    fn packaged_engines() {
        let package =
            PathBuf::from(std::env::var_os("V2DPI_PACKAGE_DIR").expect("V2DPI_PACKAGE_DIR"));
        for name in PROFILES {
            let profile = crate::builtin_profile(name).unwrap();
            crate::check_profile(&profile, &package).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let mut custom = builtin(Path::new("all-vless.json")).unwrap();
        custom["lists"]["custom.txt"] = json!("www.example.org\n");
        custom["dpiArguments"] = json!([
            "--filter-tcp=443",
            "--hostlist=[списки]/custom.txt",
            "--dpi-desync=multisplit",
            "--dpi-desync-split-pos=1"
        ]);
        crate::check_profile(&custom.to_string(), &package).unwrap();
    }
}
