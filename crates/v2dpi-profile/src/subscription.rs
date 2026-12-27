use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet};

use crate::vless::{parse_link, Node};

pub fn parse_subscription(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let text = subscription_text(bytes)?;
    let contents = text.trim_start_matches('\u{feff}').trim();
    if contents.starts_with(['[', '{']) {
        let body: Value =
            serde_json::from_str(contents).map_err(|_| "Не удалось прочитать JSON подписки")?;
        let profiles = body
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(&body));
        return collect_servers(profiles.iter().flat_map(|profile| {
            let name: String = profile["remarks"]
                .as_str()
                .filter(|s| !s.contains("://"))
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
            profile["outbounds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |out| happ_link(out, &name).map(Cow::Owned))
        }));
    }
    collect_servers(contents.lines().map(str::trim).map(Cow::Borrowed))
}

// A subscription is a source of servers only. Never install provider DNS,
// listeners, chains, routing rules or custom certificate verification.
fn happ_link(out: &Value, name: &str) -> Option<String> {
    let stream = &out["streamSettings"];
    if out["protocol"] != "vless"
        || !out["proxySettings"].is_null()
        || (!stream["sockopt"].is_null() && !stream["sockopt"].is_object())
        || !stream["sockopt"]["dialerProxy"].is_null()
    {
        return None;
    }
    let settings = &out["settings"];
    let user = if let Some(peers) = settings.get("vnext") {
        if peers.as_array()?.len() != 1 || peers[0]["users"].as_array()?.len() != 1 {
            return None;
        }
        &peers[0]["users"][0]
    } else {
        settings
    };
    if !user["encryption"].is_null() && !matches!(user["encryption"].as_str(), Some("" | "none")) {
        return None;
    }
    for field in ["tcpSettings", "rawSettings"] {
        if !stream[field].is_null() && !stream[field].is_object() {
            return None;
        }
        let header = &stream[field]["header"];
        if !header.is_null() && header["type"] != "none" {
            return None;
        }
    }
    let xhttp = &stream["xhttpSettings"];
    let grpc = &stream["grpcSettings"];
    if (stream["network"] == "grpc" && !grpc.is_object())
        || (!grpc["multiMode"].is_null() && !grpc["multiMode"].is_boolean())
        || (matches!(stream["network"].as_str(), Some("xhttp" | "splithttp")) && !xhttp.is_object())
    {
        return None;
    }
    if !stream["splithttpSettings"].is_null()
        || !xhttp["headers"].is_null()
        || !xhttp["downloadSettings"].is_null()
    {
        return None;
    }
    let tls = &stream[if stream["security"] == "reality" {
        "realitySettings"
    } else {
        "tlsSettings"
    }];
    if (!tls.is_null() && !tls.is_object())
        || [
            "allowInsecure",
            "insecure",
            "skipCertVerify",
            "disableSystemRoot",
        ]
        .iter()
        .any(|k| !tls[*k].is_null() && tls[*k] != false)
        || [
            "certificates",
            "pinnedPeerCertificateChainSha256",
            "pinnedPeerCertificatePublicKeySha256",
            "pinnedPeerCertSha256",
            "verifyPeerCertInNames",
            "verifyPeerCertByName",
            "verifyPeerCertByIP",
        ]
        .iter()
        .any(|k| !tls[*k].is_null())
    {
        return None;
    }
    Some(Node::import(out).ok()?.subscription_link(name))
}

pub fn subscription_text(bytes: &[u8]) -> Result<Cow<'_, str>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "Подписка не содержит текста UTF-8")?
        .trim_start_matches('\u{feff}')
        .trim();
    if text.starts_with(['[', '{']) || text.contains("://") {
        Ok(text.into())
    } else {
        let compact: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
        let decoded = [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
            .iter()
            .find_map(|b| b.decode(&compact).ok())
            .and_then(|v| String::from_utf8(v).ok())
            .ok_or("Нужны ссылки VLESS, Base64 или JSON Happ")?;
        Ok(decoded.into())
    }
}

fn collect_servers<'a>(
    links: impl Iterator<Item = Cow<'a, str>>,
) -> Result<Vec<(String, String)>, String> {
    let mut seen = HashSet::new();
    let mut servers = Vec::new();
    for uri in links {
        if !uri.starts_with("vless://") {
            continue;
        }
        if let Ok(server) = parse_link(&uri) {
            if seen.insert(server.node.identity()) {
                servers.push((server.name, uri.into_owned()));
                if servers.len() > 1024 {
                    return Err("В подписке больше 1024 серверов".into());
                }
            }
        }
    }
    if servers.is_empty() {
        return Err("В подписке нет поддерживаемых серверов VLESS".into());
    }
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile(ip: &str) -> Value {
        json!({
            "remarks": "🇫🇮 Узел + #2",
            "inbounds": [{"protocol":"socks"}],
            "routing": {"rules":[{"outboundTag":"external"}]},
            "outbounds":[
                {"protocol":"vless", "settings":{"vnext":[{
                    "address":ip,"port":443,
                    "users":[{"id":"11111111-1111-4111-8111-111111111111","flow":"xtls-rprx-vision","encryption":"none"}]
                }]},
                "streamSettings":{"network":"tcp","security":"reality","realitySettings":{
                    "serverName":"front.example.org","publicKey":"A".repeat(43),
                    "shortId":"beef","fingerprint":"chrome","spiderX":"/a?b=1&c=2"
                }}},
                {"protocol":"freedom","tag":"external"}, {"protocol":"blackhole"}
            ]
        })
    }

    #[test]
    fn happ_multiple_servers_round_trip() {
        let p = profile("192.0.2.1");
        let q = profile("192.0.2.2");
        let json = json!([p, q, p]).to_string();
        let rows = parse_subscription(json.as_bytes()).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows,
            parse_subscription(URL_SAFE_NO_PAD.encode(&json).as_bytes()).unwrap()
        );
        for ((name, link), expected) in rows.iter().zip([p, q]) {
            assert_eq!(name, "🇫🇮 Узел + #2");
            let server = parse_link(link).unwrap();
            assert_eq!(
                server.node.identity(),
                Node::import(&expected["outbounds"][0]).unwrap().identity()
            );
            assert!(!link.contains("external"));
            assert!(!link.contains("socks"));
        }
    }

    #[test]
    fn happ_single_tls_preserves_transport_and_escaping() {
        for transport in [
            json!({"network":"grpc","security":"tls","grpcSettings":{"serviceName":"svc/a+b#test","multiMode":true}}),
            json!({"network":"xhttp","security":"tls","xhttpSettings":{"path":"/a?b=1&c=+","mode":"auto"}}),
        ] {
            let mut p = profile("node.example.org");
            p["outbounds"][0]["settings"] =
                json!({"id":"some/id@x","address":"node.example.org","port":443});
            p["outbounds"][0]["streamSettings"] = transport;
            p["outbounds"][0]["streamSettings"]["tlsSettings"] = json!({"alpn":["h2","http/1.1"]});
            let rows = parse_subscription(p.to_string().as_bytes()).unwrap();
            assert_eq!(
                parse_link(&rows[0].1).unwrap().node.identity(),
                Node::import(&p["outbounds"][0]).unwrap().identity()
            );
        }
    }

    #[test]
    fn happ_rejects_malformed_and_unsafe_servers() {
        let valid = profile("192.0.2.2");
        let mut chain = valid.clone();
        chain["outbounds"][0]["proxySettings"] = json!({"tag":"external"});
        let mut invalid = valid.clone();
        invalid["outbounds"][0]["streamSettings"]["realitySettings"]["publicKey"] =
            json!("invalid");
        let mut insecure = valid.clone();
        insecure["outbounds"][0]["streamSettings"]["realitySettings"]["allowInsecure"] =
            json!(true);
        let mut users = valid.clone();
        users["outbounds"][0]["settings"]["vnext"][0]["users"]
            .as_array_mut()
            .unwrap()
            .push(json!({}));
        for bad in [
            insecure,
            chain,
            invalid,
            users,
            json!({"remarks":"vless://secret@example.org:443?security=tls"}),
        ] {
            assert!(parse_subscription(bad.to_string().as_bytes()).is_err());
            assert_eq!(
                parse_subscription(json!([bad, valid]).to_string().as_bytes())
                    .unwrap()
                    .len(),
                1
            );
        }
        for input in ["[]", "[", "{}", "{secret}", "[] trailing"] {
            assert!(!parse_subscription(input.as_bytes())
                .unwrap_err()
                .contains("secret"));
        }
    }
}
