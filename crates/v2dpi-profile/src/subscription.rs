use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use std::collections::HashSet;

use crate::vless::parse_link;

pub fn parse_subscription(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    parse_lines(&subscription_text(bytes)?)
}

pub fn subscription_text(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "Подписка не содержит текста UTF-8")?
        .trim_start_matches('\u{feff}')
        .trim();
    if text.contains("://") {
        Ok(text.into())
    } else {
        let compact: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
        let decoded = [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
            .iter()
            .find_map(|b| b.decode(&compact).ok())
            .and_then(|v| String::from_utf8(v).ok())
            .ok_or("Ожидался список ссылок или подписка в Base64")?;
        Ok(decoded.into())
    }
}

fn parse_lines(contents: &str) -> Result<Vec<(String, String)>, String> {
    let mut seen = HashSet::new();
    let mut servers = Vec::new();
    for uri in contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if !uri.starts_with("vless://") {
            continue;
        }
        if let Ok(server) = parse_link(uri) {
            if seen.insert(server.node.identity()) {
                servers.push((server.name, uri.to_owned()));
                if servers.len() > 1024 {
                    return Err("В подписке больше 1024 серверов".into());
                }
            }
        }
    }
    if servers.is_empty() {
        return Err("В подписке нет поддерживаемых серверов VLESS TCP с TLS или REALITY".into());
    }
    Ok(servers)
}
