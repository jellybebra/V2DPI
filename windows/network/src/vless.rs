use anyhow::{ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use std::{borrow::Cow, collections::HashMap};
use url::Url;

// URLComponents on macOS treats '+' as a literal in a VLESS link. Form decoding
// would change an ECH blob or a REALITY key before it reached Xray.
fn decoded(value: &str) -> Result<Cow<'_, str>> {
    let value = percent_decode_str(value)
        .decode_utf8()
        .context("Некорректная кодировка ссылки")?;
    ensure!(
        !value.chars().any(char::is_control),
        "Недопустимый символ в ссылке"
    );
    Ok(value)
}

/// Produce the same narrow data-only raw/TLS or REALITY outbound as the Mac
/// importer. Socket binding is added by the worker, never taken from the link.
pub fn xray(link: &str) -> Result<Value> {
    let link = link.trim();
    ensure!(
        link.len() <= 16384 && !link.chars().any(char::is_control),
        "Некорректная ссылка VLESS"
    );
    let url = Url::parse(link).context("Некорректная ссылка VLESS")?;
    ensure!(
        url.scheme() == "vless" && url.password().is_none() && matches!(url.path(), "" | "/"),
        "Нужна ссылка vless:// с ID, адресом сервера и портом"
    );
    let user = decoded(url.username())?;
    ensure!(!user.is_empty() && user.len() <= 128, "Неверный ID узла");
    let host = url.host_str().context("В ссылке нет адреса сервера")?;
    ensure!(
        host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')),
        "Укажите имя сервера или его IPv4-адрес"
    );
    let port = url
        .port()
        .filter(|p| *p != 0)
        .context("Укажите порт от 1 до 65535")?;
    let mut opts = HashMap::new();
    for item in url
        .query()
        .unwrap_or("")
        .split('&')
        .filter(|v| !v.is_empty())
    {
        let (k, v) = item.split_once('=').unwrap_or((item, ""));
        let key = decoded(k)?;
        ensure!(
            matches!(
                &*key,
                "security"
                    | "type"
                    | "sni"
                    | "fp"
                    | "alpn"
                    | "pbk"
                    | "sid"
                    | "spx"
                    | "pqv"
                    | "flow"
                    | "encryption"
                    | "ech"
                    | "headerType"
                    | "allowInsecure"
                    | "support-x25519mlkem768"
            ),
            "В ссылке есть неизвестный параметр"
        );
        ensure!(
            opts.insert(key, decoded(v)?).is_none(),
            "В ссылке повторяется параметр"
        );
    }
    let get = |k: &str| opts.get(k).map(|v| &**v).unwrap_or("");
    let security = get("security");
    ensure!(
        matches!(security, "tls" | "reality")
            && matches!(get("type"), "" | "tcp" | "raw")
            && matches!(get("headerType"), "" | "none")
            && matches!(get("allowInsecure"), "" | "0" | "false"),
        "Поддерживается VLESS поверх TCP с TLS или REALITY и проверкой сертификата"
    );
    let flow = match get("flow") {
        "" => "",
        "xtls-rprx-vision" | "xtls-rprx-vision-udp443" => "xtls-rprx-vision-udp443",
        _ => anyhow::bail!("Неизвестный VLESS flow"),
    };
    let mut tls = json!({"serverName": if get("sni").is_empty() {host} else {get("sni")},
        "fingerprint":get("fp")});
    if security == "reality" {
        let key = get("pbk").replace('+', "-").replace('/', "_");
        let key = key.trim_end_matches('=');
        ensure!(
            URL_SAFE_NO_PAD.decode(key).is_ok_and(|b| b.len() == 32),
            "Некорректный публичный ключ REALITY"
        );
        let sid = get("sid");
        ensure!(
            sid.len() <= 16
                && sid.len().is_multiple_of(2)
                && sid.bytes().all(|b| b.is_ascii_hexdigit()),
            "Некорректный short ID REALITY"
        );
        ensure!(
            get("alpn").is_empty() && !opts.contains_key("ech"),
            "Эти параметры TLS не поддерживаются для REALITY"
        );
        ensure!(
            !opts.contains_key("support-x25519mlkem768")
                || matches!(get("support-x25519mlkem768"), "true" | "false"),
            "Некорректный параметр support-x25519mlkem768"
        );
        tls["publicKey"] = json!(key);
        tls["shortId"] = json!(sid);
        tls["spiderX"] = json!(get("spx"));
        tls["mldsa65Verify"] = json!(get("pqv"));
    } else {
        ensure!(
            !opts.contains_key("support-x25519mlkem768")
                && ["pbk", "sid", "spx", "pqv"]
                    .iter()
                    .all(|k| get(k).is_empty()),
            "Параметры REALITY требуют security=reality"
        );
        tls["alpn"] = json!(get("alpn")
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>());
        if !get("ech").is_empty() {
            let ech = get("ech");
            ensure!(
                ech.len() <= 4096 && STANDARD.decode(ech).is_ok(),
                "Нужна встроенная конфигурация ECH в base64"
            );
            tls["echConfigList"] = json!(ech);
        }
    }
    let settings = if security == "tls" {
        "tlsSettings"
    } else {
        "realitySettings"
    };
    Ok(
        json!({"protocol":"vless","settings":{"address":host,"port":port,"id":user,
        "encryption":opts.get("encryption").map(|v|&**v).unwrap_or("none"),"flow":flow},
        "streamSettings":{"network":"raw","security":security,(settings):tls}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const LINK: &str = "vless://custom%20id@node.example:443";
    #[test]
    fn tls_preserves_original_fields_and_base64() {
        let o = xray(&format!(
            "{LINK}?type=tcp&security=tls&alpn=h2%2Chttp%2F1.1&ech=+w==#Work"
        ))
        .unwrap();
        assert_eq!(o["settings"]["id"], "custom id");
        assert_eq!(
            o["streamSettings"]["tlsSettings"],
            json!({"alpn":["h2","http/1.1"],"serverName":"node.example","fingerprint":"","echConfigList":"+w=="})
        );
    }
    #[test]
    fn reality_preserves_original_fields_and_vision_udp() {
        let key = URL_SAFE_NO_PAD.encode([42; 32]);
        let o=xray(&format!("{LINK}?type=raw&security=reality&sni=domain.example&pbk={key}&sid=ab12&spx=%2Fping&pqv=sample&fp=chrome&flow=xtls-rprx-vision")).unwrap();
        assert_eq!(
            o["streamSettings"]["realitySettings"],
            json!({"serverName":"domain.example","publicKey":key,"shortId":"ab12","spiderX":"/ping","mldsa65Verify":"sample","fingerprint":"chrome"})
        );
        assert_eq!(o["settings"]["flow"], "xtls-rprx-vision-udp443");
    }
    #[test]
    fn reject_insecure_or_ambiguous_links() {
        for q in [
            "security=none",
            "security=tls&type=ws",
            "security=tls&allowInsecure=1",
            "security=reality&pbk=invalid",
            "security=tls&security=reality",
            "security=tls&pqv=example",
            "security=tls&ech=https%3A%2F%2Fexample.org",
        ] {
            assert!(xray(&format!("{LINK}?{q}")).is_err());
        }
    }
}
