#[cfg(any(windows, test))]
use anyhow::Context;
use anyhow::{bail, Result};
#[cfg(any(windows, test))]
use serde_json::json;
use serde_json::Value;
use std::path::Path;

pub(crate) fn builtin(path: &Path) -> Result<Value> {
    macro_rules! profile {
        ($name:literal) => {
            include_str!(concat!("../../../profiles/", $name, ".json"))
        };
    }
    let data = match path.file_name().and_then(|s| s.to_str()) {
        Some("youtube-3ggl-direct.json") => profile!("youtube-3ggl-direct"),
        Some("discord-vless.json") => profile!("discord-vless"),
        Some("githubassets-vless.json") => profile!("githubassets-vless"),
        Some("all-vless.json") => profile!("all-vless"),
        Some("all-except-ru-vless.json") => profile!("all-except-ru-vless"),
        _ => bail!("Этот профиль не поддерживается в Windows"),
    };
    Ok(serde_json::from_str(data)?)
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
        "outbounds":[{"type":"direct","tag":"direct"},{"type":"socks","tag":"dpi","server":"127.0.0.1","server_port":broker_port,"version":"5"}, {"type":"socks","tag":"vless","server":"127.0.0.1","server_port":xray_port,"version":"5"}],
        "dns":dns, "route":route
    }))
}

#[cfg(any(windows, test))]
pub(crate) fn winws_args(profile: &Value, interface: u32) -> Result<Vec<String>> {
    let strategy = profile["dpiArguments"].as_array().context("dpiArguments")?;
    if strategy.is_empty()
        || strategy
            .split(|arg| arg == "--new")
            .all(|section| section.iter().any(|arg| arg == "--skip"))
    {
        return Ok(vec![]);
    }
    // Capture only physical sockets opened by the SOCKS broker. Other apps,
    // direct outbounds and VLESS connections keep their original packets.
    let mut args=vec![format!(
        "--wf-raw=ip and !impostor and !loopback and ifIdx == {interface} and ((outbound and ((tcp and tcp.SrcPort >= 41000 and tcp.SrcPort <= 42023) or (udp and udp.SrcPort >= 41000 and udp.SrcPort <= 42023))) or (inbound and ((tcp and tcp.DstPort >= 41000 and tcp.DstPort <= 42023) or (udp and udp.DstPort >= 41000 and udp.DstPort <= 42023))))"
    )];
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

    const PROFILES: [&str; 5] = [
        "all-vless.json",
        "discord-vless.json",
        "githubassets-vless.json",
        "youtube-3ggl-direct.json",
        "all-except-ru-vless.json",
    ];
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
            let args = winws_args(&profile, 17).unwrap();
            assert_eq!(
                args.is_empty(),
                matches!(name, "all-vless.json" | "all-except-ru-vless.json")
            );
            assert!(!args.join(" ").contains("[списки]"));
        }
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
    fn discord_vless_variant_keeps_the_rest_of_the_base_policy() {
        let mut base = builtin(Path::new("youtube-3ggl-direct.json")).unwrap();
        let mut variant = builtin(Path::new("discord-vless.json")).unwrap();
        assert_ne!(base["name"], variant["name"]);
        variant["name"] = base["name"].clone();
        let rules = variant["routing"]["rules"].as_array_mut().unwrap();
        let process_index = rules
            .iter()
            .position(|r| r.get("process_name").is_some())
            .unwrap();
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
        let index = base_rules
            .iter()
            .position(|r| r.get("process_name").is_some())
            .unwrap();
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
