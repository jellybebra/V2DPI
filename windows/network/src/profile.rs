use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn builtin(path: &Path) -> Result<Value> {
    macro_rules! profile {
        ($name:literal) => {
            include_str!(concat!("../../../profiles/", $name, ".json"))
        };
    }
    let data = match path.file_name().and_then(|s| s.to_str()) {
        Some("youtube-autocache.json") => profile!("youtube-autocache"),
        Some("youtube-3ggl-direct.json") => profile!("youtube-3ggl-direct"),
        Some("youtube-skip-local-caches.json") => profile!("youtube-skip-local-caches"),
        Some("default.json") => profile!("default"),
        Some("github-assets-vless.json") => profile!("github-assets-vless"),
        Some("youtube-vless.json") => profile!("youtube-vless"),
        Some("youtube-short-window.json") => profile!("youtube-short-window"),
        Some("all-except-ru-vless.json") => profile!("all-except-ru-vless"),
        _ => bail!("Этот профиль не поддерживается в Windows"),
    };
    Ok(serde_json::from_str(data)?)
}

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

    const PROFILES: [&str; 8] = [
        "default.json",
        "youtube-autocache.json",
        "youtube-3ggl-direct.json",
        "youtube-skip-local-caches.json",
        "github-assets-vless.json",
        "youtube-short-window.json",
        "youtube-vless.json",
        "all-except-ru-vless.json",
    ];
    #[test]
    fn profiles_use_native_windows_outbounds_and_dns() {
        for name in PROFILES {
            let profile = builtin(Path::new(name)).unwrap();
            let config = sing_config(&profile, 49880, 49222, 49223).unwrap();
            assert!(config["inbounds"][0].get("route_exclude_address").is_none());
            assert_eq!(config["outbounds"][2]["server_port"], 49880);
            assert_eq!(config["dns"]["servers"][0]["server_port"], 49223);
            assert_eq!(config["route"]["final"], profile["routing"]["final"]);
            assert_eq!(config["outbounds"][1]["server_port"], 49222);
            let args = winws_args(&profile, 17).unwrap();
            assert_eq!(args.is_empty(), name == "all-except-ru-vless.json");
            assert!(!args.join(" ").contains("[списки]"));
        }
        assert!(builtin(Path::new("youtube-autocache.json")).is_ok());
    }

    #[test]
    fn managed_dns_port_respects_other_dial_options_and_explicit_ports() {
        let mut policy = builtin(Path::new("default.json")).unwrap();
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
        let mut custom = builtin(Path::new("default.json")).unwrap();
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
