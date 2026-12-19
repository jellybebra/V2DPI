//! Public peer directory. No account data or WireGuard keys are sent to the directory.
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::net::Ipv4Addr;

const DIRECTORY: &str =
    "https://raw.githubusercontent.com/qdm12/gluetun-servers/main/pkg/servers/protonvpn.json";

pub fn servers() -> Result<Vec<Value>> {
    let mut data = Vec::new();
    super::fetch(DIRECTORY, &mut data, 8 * 1024 * 1024, 20, false, None)?;
    parse(&data)
}

fn parse(data: &[u8]) -> Result<Vec<Value>> {
    let directory: Value = serde_json::from_slice(data)?;
    let entries = directory["servers"]
        .as_array()
        .context("Нет списка серверов Proton VPN")?;
    let mut servers = Vec::new();
    for row in entries {
        if row["free"] != true
            || row["vpn"] != "wireguard"
            || row["secure_core"] == true
            || row["tor"] == true
        {
            continue;
        }
        let (Some(name), Some(host), Some(key), Some(ip)) = (
            row["server_name"].as_str(),
            row["hostname"].as_str(),
            row["wgpubkey"].as_str(),
            row["ips"][0]
                .as_str()
                .and_then(|s| s.parse::<Ipv4Addr>().ok()),
        ) else {
            continue;
        };
        let Some(country) = name.get(..2) else {
            continue;
        };
        if !country.bytes().all(|c| c.is_ascii_uppercase())
            || !name
                .split_once('#')
                .is_some_and(|(_, n)| n.parse::<u32>().is_ok())
            || !host.ends_with(".protonvpn.net")
            || ip.is_private()
            || ip.is_loopback()
            || ip.is_link_local()
            || !STANDARD
                .decode(key)
                .is_ok_and(|bytes| bytes.len() == 32 && bytes.iter().any(|&b| b != 0))
        {
            continue;
        }
        servers.push(json!({"country":country,"city":row["city"],"name":name,
            "free":row["free"]==true,"ip":ip,"publicKey":key}));
    }
    ensure!(!servers.is_empty(), "В каталоге нет серверов Proton VPN");
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_free_regular_wireguard_peers() {
        let good = json!({"vpn":"wireguard","free":true,"hostname":"node-us-1.protonvpn.net","server_name":"US-FREE#7","ips":["192.0.2.7"],"wgpubkey":STANDARD.encode([1;32])});
        let mut rows = vec![good.clone()];
        for (field, val) in [
            ("free", json!(false)),
            ("free", Value::Null),
            ("vpn", json!("openvpn")),
            ("secure_core", json!(true)),
            ("wgpubkey", json!("bad")),
            ("ips", json!(["127.0.0.1"])),
        ] {
            let mut bad = good.clone();
            bad[field] = val;
            rows.push(bad);
        }
        let parsed = parse(&serde_json::to_vec(&json!({"servers":rows})).unwrap()).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0]["country"], "US");
        assert_eq!(parsed[0]["free"], true);
        assert!(parse(b"{}").is_err());
    }
    #[test]
    #[ignore = "live directory"]
    fn live_catalog() {
        let nodes = servers().unwrap();
        println!("{} peers", nodes.len());
        assert!(nodes.iter().all(|s| s["free"] == true));
        assert!(nodes.iter().any(|s| s["country"] == "US"));
    }
}
