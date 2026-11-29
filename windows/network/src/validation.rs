use anyhow::{ensure, Context, Result};
use serde_json::{Map, Value};
use std::collections::HashSet;

pub(crate) const PAYLOADS: &[&str] = &[
    "ACTIVE_DISCORD_UDP.bin",
    "quic_initial_www_google_com.bin",
    "tls_clienthello_4pda_to.bin",
    "tls_clienthello_www_google_com.bin",
    "tls_clienthello_max_ru.bin",
    "stun.bin",
    "stun2.bin",
];
pub(crate) const BASE_LISTS: &[&str] = &[
    "list-general.txt",
    "list-general-user.txt",
    "list-google.txt",
    "list-exclude.txt",
    "list-exclude-user.txt",
    "ipset-exclude.txt",
    "ipset-exclude-user.txt",
    "cloudflare-ipv4.txt",
];

fn fields<'a>(v: &'a Value, allowed: &str, where_: &str) -> Result<&'a Map<String, Value>> {
    let obj = v
        .as_object()
        .with_context(|| format!("{where_}: нужен объект"))?;
    for key in obj.keys() {
        ensure!(
            allowed.split_ascii_whitespace().any(|k| k == key),
            "{where_}: поле {key} не поддерживается в Windows"
        );
    }
    Ok(obj)
}

fn rules(v: &Value, dns: bool) -> Result<()> {
    for rule in v.as_array().context("rules: нужен массив")? {
        let common = "action type mode rules invert inbound ip_version network protocol domain domain_suffix domain_keyword domain_regex ip_cidr ip_is_private source_ip_cidr source_ip_is_private port port_range source_port source_port_range";
        let extra = if dns {
            "query_type server client_subnet disable_cache rewrite_ttl strategy rcode answer authority additional method no_drop"
        } else {
            "outbound override_address override_port timeout sniffers strategy server method no_drop process_name process_path"
        };
        fields(rule, &format!("{common} {extra}"), "rules")?;
        if let Some(tag) = rule.get("outbound") {
            ensure!(
                matches!(tag.as_str(), Some("direct" | "vless" | "dpi")),
                "Неизвестный исходящий маршрут"
            );
        }
        if let Some(children) = rule.get("rules") {
            rules(children, dns)?;
        }
        // Allow lists of primitive matchers, never nested config objects outside
        // the rule tree. File-backed matchers and remote rule sets are excluded.
        for (k, val) in rule.as_object().unwrap() {
            if k != "rules" {
                ensure!(
                    !val.is_object()
                        && val
                            .as_array()
                            .is_none_or(|a| a.iter().all(|v| !v.is_array() && !v.is_object())),
                    "Недопустимое значение {k}"
                );
            }
        }
    }
    Ok(())
}

fn filename(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".txt") else {
        return false;
    };
    let upper = stem.to_ascii_uppercase();
    !stem.is_empty()
        && name.len() <= 80
        && stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        && !matches!(upper.as_str(), "CON" | "NUL" | "AUX" | "PRN")
        && !(upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit())
}

fn dpi(arg: &str, lists: &Map<String, Value>) -> Result<()> {
    ensure!(
        !arg.chars().any(char::is_control) && arg.len() < 8192,
        "Некорректный аргумент DPI"
    );
    if matches!(arg, "--new" | "--skip" | "--wssize-ramp") {
        return Ok(());
    }
    let (flag, value) = arg
        .split_once('=')
        .context("Аргумент DPI требует значения")?;
    let list = matches!(
        flag,
        "--hostlist" | "--hostlist-exclude" | "--ipset" | "--ipset-exclude"
    );
    let payload = matches!(
        flag,
        "--dpi-desync-fake-http"
            | "--dpi-desync-fake-tls"
            | "--dpi-desync-fake-unknown"
            | "--dpi-desync-fake-syndata"
            | "--dpi-desync-fake-quic"
            | "--dpi-desync-fake-wireguard"
            | "--dpi-desync-fake-dht"
            | "--dpi-desync-fake-discord"
            | "--dpi-desync-fake-stun"
            | "--dpi-desync-fake-unknown-udp"
            | "--dpi-desync-split-seqovl-pattern"
            | "--dpi-desync-fakedsplit-pattern"
            | "--dpi-desync-udplen-pattern"
    );
    if list || payload {
        if let Some((prefix, name)) = value.split_once("[списки]/") {
            let offset = prefix
                .strip_prefix('+')
                .and_then(|v| v.strip_suffix('@'))
                .and_then(|v| v.parse::<u16>().ok());
            ensure!(
                prefix.is_empty() || (payload && (prefix == "@" || offset.is_some())),
                "Некорректная ссылка на файл DPI"
            );
            ensure!(
                if list {
                    lists.contains_key(name) || BASE_LISTS.contains(&name)
                } else {
                    PAYLOADS.contains(&name)
                },
                "Не найден разрешённый файл DPI: {name}"
            );
        } else {
            let inline = value.strip_prefix("0x");
            ensure!(
                payload
                    && inline.is_some_and(|s| !s.is_empty()
                        && s.len().is_multiple_of(2)
                        && s.bytes().all(|c| c.is_ascii_hexdigit())),
                "Нужна ссылка [списки]/имя или hex-данные"
            );
        }
    } else {
        ensure!(
            matches!(
                flag,
                "--filter-l3"
                    | "--filter-tcp"
                    | "--filter-udp"
                    | "--filter-l7"
                    | "--hostlist-domains"
                    | "--hostlist-exclude-domains"
                    | "--ipset-ip"
                    | "--ipset-exclude-ip"
                    | "--dpi-desync"
                    | "--dpi-desync-split-seqovl"
                    | "--dpi-desync-repeats"
                    | "--dpi-desync-split-pos"
                    | "--dpi-desync-ts-increment"
                    | "--dpi-desync-fooling"
                    | "--dpi-desync-any-protocol"
                    | "--dpi-desync-hostfakesplit-mod"
                    | "--dpi-desync-ttl"
                    | "--dpi-desync-ttl6"
                    | "--dpi-desync-autottl"
                    | "--dpi-desync-cutoff"
                    | "--dpi-desync-start"
                    | "--dpi-desync-fake-tls-mod"
                    | "--ip-id"
                    | "--wssize"
                    | "--wsize"
                    | "--wssize-cutoff"
                    | "--wssize-forced-cutoff"
                    | "--ipcache-lifetime"
                    | "--ipcache-hostname"
            ),
            "Аргумент DPI {flag} не поддерживается в Windows"
        );
        ensure!(
            !value.is_empty()
                && !value
                    .chars()
                    .any(|c| matches!(c, '@' | '\\' | '[' | ']' | '"') || c.is_whitespace()),
            "Некорректное значение {flag}"
        );
    }
    Ok(())
}

pub(crate) fn parse(text: &str) -> Result<Value> {
    ensure!(text.len() <= 1_000_000, "JSON профиля превышает 1 МБ");
    let p: Value = serde_json::from_str(text)?;
    fields(
        &p,
        "name fastRetry youtubeStartupRetry routing dns dpiArguments lists",
        "Профиль",
    )?;
    ensure!(
        p["name"]
            .as_str()
            .is_some_and(|n| !n.trim().is_empty() && !n.chars().any(char::is_control)),
        "Укажите имя профиля"
    );
    ensure!(
        p["fastRetry"].is_boolean(),
        "fastRetry должен быть true или false"
    );
    if let Some(retry) = p.get("youtubeStartupRetry") {
        ensure!(
            retry.is_boolean(),
            "youtubeStartupRetry должен быть true или false"
        );
    }
    fields(
        &p["routing"],
        "rules final default_domain_resolver",
        "routing",
    )?;
    ensure!(
        matches!(
            p["routing"]["final"].as_str(),
            Some("direct" | "vless" | "dpi")
        ),
        "Неизвестный основной маршрут"
    );
    ensure!(
        p["routing"]
            .get("default_domain_resolver")
            .is_none_or(Value::is_string),
        "Нужен тег DNS для default_domain_resolver"
    );
    rules(&p["routing"]["rules"], false)?;
    fields(&p["dns"],"servers rules final strategy reverse_mapping independent_cache disable_cache disable_expire cache_capacity client_subnet","dns")?;
    rules(&p["dns"]["rules"], true)?;
    for srv in p["dns"]["servers"]
        .as_array()
        .context("dns.servers: нужен массив")?
    {
        fields(
            srv,
            "type tag server server_port tls detour domain_resolver path",
            "dns.servers",
        )?;
        ensure!(
            matches!(
                srv["type"].as_str(),
                Some("tcp" | "udp" | "tls" | "https" | "quic")
            ),
            "Этот тип DNS не поддерживается"
        );
        if let Some(path) = srv.get("path") {
            ensure!(
                srv["type"] == "https"
                    && path
                        .as_str()
                        .is_some_and(|p| p.starts_with('/') && !p.starts_with("//")),
                "Недопустимый путь DoH"
            );
        }
        if let Some(tls) = srv.get("tls") {
            fields(
                tls,
                "enabled server_name alpn min_version max_version",
                "DNS TLS",
            )?;
        }
        ensure!(
            srv.get("domain_resolver").is_none_or(Value::is_string),
            "Нужен тег DNS"
        );
        ensure!(
            srv.get("detour")
                .is_none_or(|d| d == "direct" || d == "vless"),
            "Неизвестный маршрут DNS"
        );
    }
    let lists = p["lists"].as_object().context("lists: нужен объект")?;
    ensure!(lists.len() <= 64, "Слишком много списков");
    let mut names = HashSet::new();
    for (name, data) in lists {
        ensure!(
            filename(name)
                && names.insert(name.to_ascii_lowercase())
                && BASE_LISTS
                    .iter()
                    .all(|s| !s.eq_ignore_ascii_case(name) || s == name),
            "Недопустимое имя списка"
        );
        let data = data.as_str().context("Список должен содержать текст")?;
        ensure!(!data.contains('\0'), "Список содержит NUL");
    }
    let args = p["dpiArguments"]
        .as_array()
        .context("dpiArguments: нужен массив")?;
    ensure!(
        args.len() <= 1024
            && args
                .iter()
                .map(|a| a.as_str().map_or(0, str::len) + 3)
                .sum::<usize>()
                < 28000,
        "Аргументы DPI превышают лимит Windows"
    );
    for a in args {
        let arg = a.as_str().context("Аргумент DPI должен быть строкой")?;
        dpi(arg, lists)?;
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn elevated_engines_only_accept_data_and_scoped_files() {
        let original = crate::profile::builtin(Path::new("default.json")).unwrap();
        for (field, bad) in [
            ("lists", json!({"../config.txt":"bad"})),
            ("lists", json!({"CoM1.txt":"bad"})),
            ("dpiArguments", json!(["--wf-raw=true"])),
            ("dpiArguments", json!(["--hostlist=C:\\outside.txt"])),
            ("dpiArguments", json!(["--ipset=[списки]/../ip.txt"])),
            (
                "dpiArguments",
                json!(["--dpi-desync-fake-tls=@outside.bin"]),
            ),
            (
                "dns",
                json!({"rules":[],"servers":[{"type":"hosts","path":"outside.txt"}]}),
            ),
            (
                "routing",
                json!({"final":"direct","rules":[],"rule_set":[{"type":"local","path":"outside.srs"}]}),
            ),
        ] {
            let mut p = original.clone();
            p[field] = bad;
            assert!(parse(&p.to_string()).is_err(), "{field}");
        }
        for name in [
            "youtube-autocache.json",
            "youtube-3ggl-direct.json",
            "youtube-skip-local-caches.json",
        ] {
            let json = crate::builtin_profile(name).unwrap();
            assert_eq!(parse(&json).unwrap()["youtubeStartupRetry"], true);
        }
    }
}
