//! A WireGuard profile is a local credential. Only the outbound tag
//! (including the first hop) is portable.
use crate::transport;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::net::Ipv4Addr;

const HOPS: [&str; 2] = ["vless", "warp"];

pub fn matches(tag: &str, requested: &str) -> bool {
    tag.strip_prefix("wireguard-")
        .is_some_and(|hop| HOPS.contains(&hop) && (requested == hop || requested == "wireguard"))
}

fn key(value: &str) -> Result<&str> {
    ensure!(
        STANDARD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() == 32 && bytes.iter().any(|&b| b != 0)),
        "Неверный ключ WireGuard"
    );
    Ok(value)
}

fn file_keys(text: &str) -> Result<(&str, &str, Ipv4Addr)> {
    ensure!(text.len() <= 16384, "Конфигурация WireGuard больше 16 КБ");
    let mut section = "";
    let mut fields = std::collections::HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(['#', ';']).next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        match (section, line) {
            ("", "[Interface]") | ("[Interface]", "[Peer]") => {
                section = line;
                continue;
            }
            (_, "[Peer]") => bail!("Нужна конфигурация WireGuard с одним сервером"),
            _ => {}
        }
        let (name, value) = line
            .split_once('=')
            .context("Неверный формат файла WireGuard .conf")?;
        let name = name.trim();
        ensure!(
            matches!(
                (section, name),
                ("[Interface]", "Address" | "PrivateKey" | "DNS" | "MTU")
                    | (
                        "[Peer]",
                        "PublicKey" | "Endpoint" | "AllowedIPs" | "PersistentKeepalive"
                    )
            ),
            "Неподдерживаемая строка в конфигурации WireGuard"
        );
        ensure!(
            fields.insert(name, value.trim()).is_none(),
            "Повтор поля {name} в конфигурации WireGuard"
        );
    }
    let get = |name| {
        fields
            .get(name)
            .copied()
            .with_context(|| format!("В конфигурации WireGuard нет поля {name}"))
    };
    ensure!(
        get("Address")?
            .split(',')
            .any(|ip| ip.trim() == "10.2.0.2/32")
            && get("AllowedIPs")?
                .split(',')
                .any(|ip| ip.trim() == "0.0.0.0/0"),
        "Нужен файл WireGuard из Proton VPN"
    );
    let ip = get("Endpoint")?
        .strip_suffix(":51820")
        .and_then(|host| host.parse().ok())
        .context("Нужен адрес сервера Proton VPN с портом 51820")?;
    Ok((key(get("PrivateKey")?)?, key(get("PublicKey")?)?, ip))
}

fn server_name(name: &str) -> bool {
    name.len() <= 32
        && name.split_once('#').is_some_and(|(prefix, number)| {
            prefix.len() >= 2
                && prefix.bytes().all(|c| c.is_ascii_uppercase() || c == b'-')
                && number.parse::<u32>().is_ok()
        })
}

// A plain .conf remains usable offline, even if its peer is absent from the directory.
// An override keeps the original so switching back never needs a second download.
fn unpack(text: &str) -> Result<(String, Value)> {
    ensure!(
        text.len() <= 32768,
        "Слишком большая конфигурация Proton VPN"
    );
    if text.trim_start().starts_with('{') {
        let saved: Value = serde_json::from_str(text)
            .ok()
            .context("Не удалось прочитать настройки Proton VPN")?;
        Ok((
            saved["source"]
                .as_str()
                .context("Выберите файл .conf из Proton VPN")?
                .to_owned(),
            saved["server"].clone(),
        ))
    } else {
        Ok((text.to_owned(), Value::Null))
    }
}

pub fn proton_info(text: &str) -> Option<Value> {
    let (source, server) = unpack(text).ok()?;
    let original = source.contains("[Interface]").then(|| {
        source
            .lines()
            .filter_map(|line| line.trim().strip_prefix('#').map(str::trim))
            .find(|name| server_name(name))
            .unwrap_or("Из файла")
    });
    let selected = server["name"].as_str().filter(|name| server_name(name));
    Some(json!({"original":original,"selected":selected}))
}

pub fn select_proton(previous: Option<&str>, selection: &Value) -> Result<String> {
    ensure!(selection.is_object(), "Выберите сервер Proton VPN");
    let source = match selection.get("source") {
        Some(text) => {
            let conf = text
                .as_str()
                .context("Выберите файл .conf из Proton VPN")?
                .trim();
            // The import accepts a WireGuard file only. Legacy credentials are read from storage.
            file_keys(conf)?;
            conf.to_owned()
        }
        None => unpack(previous.context("Выберите файл .conf из Proton VPN")?)?.0,
    };
    let server = &selection["server"];
    let result = if server.is_null() {
        source
    } else {
        json!({"source":source,"server":server}).to_string()
    };
    validate(&result)?;
    Ok(result)
}

fn endpoint(text: &str) -> Result<Value> {
    let (source, server) = unpack(text)?;
    let (private, original) = if source.contains("[Interface]") {
        let (private, public, ip) = file_keys(&source)?;
        (private, Some((public, ip)))
    } else {
        (key(source.trim())?, None)
    };
    let (public, ip) = if server.is_null() {
        original.context("Выберите сервер Proton VPN")?
    } else {
        ensure!(
            server["name"].as_str().is_some_and(server_name),
            "Неверное имя сервера Proton VPN"
        );
        (
            key(server["publicKey"].as_str().unwrap_or_default())?,
            server["ip"]
                .as_str()
                .and_then(|ip| ip.parse::<Ipv4Addr>().ok())
                .context("Неверный IP сервера Proton VPN")?,
        )
    };
    ensure!(
        !ip.is_private()
            && !ip.is_loopback()
            && !ip.is_link_local()
            && !ip.is_multicast()
            && ip.octets()[0] != 0
            && ip.octets()[0] < 240
            && !ip.is_broadcast(),
        "Нужен публичный адрес сервера Proton VPN"
    );
    Ok(
        json!({"type":"wireguard","address":["10.2.0.2/32"],"mtu":1280,
        "private_key":private,"peers":[{"address":ip,"port":51820,"public_key":public,
        "allowed_ips":["0.0.0.0/0"],"persistent_keepalive_interval":25}]}),
    )
}

pub fn validate(text: &str) -> Result<()> {
    endpoint(text).map(drop)
}

pub fn configure(config: &mut Value, credential: Option<&str>) -> Result<()> {
    for hop in HOPS {
        let tag = format!("wireguard-{hop}");
        if !transport::uses(&config["route"], &config["dns"], None, &tag) {
            continue;
        }
        ensure!(
            config.get("endpoints").is_none(),
            "Выберите один маршрут до WireGuard"
        );
        let mut wg = endpoint(credential.context("Выберите файл .conf из Proton VPN")?)?;
        wg["tag"] = json!(tag);
        wg["detour"] = json!(hop);
        config["endpoints"] = json!([wg]);
    }
    Ok(())
}

// Profile validation has no access to the user's key.
pub fn check_outbounds(config: &mut Value) {
    for hop in HOPS {
        let tag = format!("wireguard-{hop}");
        if transport::uses(&config["route"], &config["dns"], None, &tag) {
            config["outbounds"]
                .as_array_mut()
                .unwrap()
                .push(transport::outbound(&tag, 0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> String {
        format!("[Interface]\r\n# US\nPrivateKey = {}\nAddress=10.2.0.2/32, fd00::2/128\nDNS=10.2.0.1\n\n[Peer]\nPublicKey={}\nAllowedIPs=0.0.0.0/0, ::/0\nEndpoint=192.0.2.9:51820\nPersistentKeepalive=25\n", STANDARD.encode([1;32]), STANDARD.encode([2;32]))
    }
    #[test]
    fn imports_ipv4_and_dual_stack_without_executing_directives() {
        let text = sample();
        let wg = endpoint(&text).unwrap();
        assert_eq!(wg["address"], json!(["10.2.0.2/32"]));
        assert_eq!(wg["peers"][0]["port"], 51820);
        assert_eq!(wg["peers"][0]["persistent_keepalive_interval"], 25);
        assert!(validate(&text.replace(", fd00::2/128", "")).is_ok());
        for bad in [
            text.replace("192.0.2.9", "127.0.0.1"),
            text.replace("51820", "0"),
            text.replace("0.0.0.0/0", "::/0"),
            text.replace("PrivateKey = ", "PrivateKey = invalid"),
            format!("{text}[Peer]"),
            format!("{text}PostUp=echo"),
            "secret".to_string(),
        ] {
            let error = validate(&bad).unwrap_err().to_string();
            assert!(!error.contains("secret") && !error.contains(&STANDARD.encode([1; 32])));
        }
    }

    #[test]
    fn reuse_proton_key_without_exposing_or_losing_the_original_peer() {
        let source = sample().replace("# US", "# US-FREE#117");
        let private = STANDARD.encode([1; 32]);
        let peer =
            json!({"name":"US-FREE#46","ip":"192.0.2.46","publicKey":STANDARD.encode([3;32])});
        let selected = select_proton(Some(&source), &json!({"server":peer})).unwrap();
        let info = proton_info(&selected).unwrap();
        assert_eq!(
            info,
            json!({"original":"US-FREE#117","selected":"US-FREE#46"})
        );
        let cfg = endpoint(&selected).unwrap();
        assert_eq!(cfg["private_key"], private);
        assert_eq!(cfg["peers"][0]["address"], peer["ip"]);
        assert_eq!(cfg["peers"][0]["public_key"], peer["publicKey"]);
        assert_eq!(select_proton(Some(&selected), &json!({})).unwrap(), source);
        let legacy = json!({"source":private,"server":peer});
        assert!(select_proton(None, &legacy).is_err());
        assert!(select_proton(None, &json!({"source":selected})).is_err());
        let imported = select_proton(None, &json!({"source":source,"server":peer})).unwrap();
        assert_eq!(endpoint(&imported).unwrap(), cfg);
        assert_eq!(proton_info(&imported), Some(info));
        let raw = select_proton(Some(&legacy.to_string()), &json!({"server":peer})).unwrap();
        assert_eq!(endpoint(&raw).unwrap(), cfg);
        assert!(proton_info(&raw).unwrap()["original"].is_null());
        assert!(select_proton(Some(&raw), &json!({})).is_err());
        for field in ["ip", "name", "publicKey"] {
            let mut bad = peer.clone();
            bad[field] = json!("127.0.0.1");
            assert!(select_proton(Some(&selected), &json!({"server":bad})).is_err());
        }
    }

    #[test]
    fn endpoint_depends_on_selected_hop_only_and_requires_a_key() {
        for hop in HOPS {
            let tag = format!("wireguard-{hop}");
            let mut cfg = json!({"route":{"rules":[{"outbound":tag}]},"outbounds":[]});
            for requested in HOPS {
                assert_eq!(
                    transport::uses(&cfg["route"], &Value::Null, None, requested),
                    hop == requested
                );
            }
            assert!(transport::uses(
                &cfg["route"],
                &Value::Null,
                None,
                "wireguard"
            ));
            assert!(configure(&mut cfg, None).is_err());
            configure(&mut cfg, Some(&sample())).unwrap();
            assert_eq!(cfg["endpoints"][0]["tag"], tag);
            assert_eq!(cfg["endpoints"][0]["detour"], hop);
        }
    }
}
