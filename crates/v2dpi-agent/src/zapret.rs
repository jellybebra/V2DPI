use super::{live_transport, read_profile};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    ffi::OsString,
    net::{Ipv4Addr, ToSocketAddrs},
    path::Path,
};
use url::Url;
use v2dpi_profile::probe::TrialRequest;

fn presets(host: &str, port: u16) -> Result<Vec<Value>> {
    let source: Value =
        serde_json::from_str(include_str!("../../../profiles/youtube-3ggl-direct.json"))?;
    let args = source["dpiArguments"].as_array().context("dpiArguments")?;
    let mut variants = Vec::new();
    let mut seen = HashSet::new();
    // Take existing HTTPS processing parameters, then scope each candidate to the
    // requested site. Keep payload files and modifiers together with their strategy.
    for section in args.split(|arg| arg == "--new") {
        let flags: Vec<&str> = section.iter().filter_map(Value::as_str).collect();
        if !flags
            .iter()
            .filter_map(|s| s.strip_prefix("--filter-tcp="))
            .any(|ports| ports.split(',').any(|p| p == "443"))
            || flags
                .iter()
                .any(|s| s.starts_with("--filter-l7=") || *s == "--skip")
        {
            continue;
        }
        let Some(method) = flags.iter().find_map(|s| s.strip_prefix("--dpi-desync=")) else {
            continue;
        };
        let selector = if let Ok(ip) = host.parse::<Ipv4Addr>() {
            format!("--ipset-ip={ip}/32")
        } else {
            format!("--hostlist-domains=^{host}")
        };
        let mut candidate = vec![format!("--filter-tcp={port}"), selector];
        // The shipping template contains simple TCP sections. Do not silently drop
        // new packet-processing flags when future catalog versions add them.
        for flag in flags {
            if flag.starts_with("--filter-")
                || flag.starts_with("--hostlist")
                || flag.starts_with("--ipset")
            {
                continue;
            }
            candidate.push(flag.to_owned());
        }
        if !seen.insert(candidate.clone()) {
            continue;
        }
        let mut doc = source.clone();
        doc["name"] = json!(format!("{} · {method}", variants.len() + 1));
        doc["dpiArguments"] = json!(candidate);
        variants.push(doc);
    }
    ensure!(!variants.is_empty(), "В каталоге нет вариантов для HTTPS");
    Ok(variants)
}

pub(super) fn run(args: &[OsString]) -> Result<(Value, bool)> {
    let mut args = args.iter();
    let url = Url::parse(
        args.next()
            .and_then(|v| v.to_str())
            .context("Нужен HTTPS URL")?,
    )?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "Нужен HTTPS URL без учётных данных и фрагмента"
    );
    let host = url.host_str().context("Нет имени сайта")?;
    let port = url.port_or_known_default().context("Нет порта сайта")?;
    let mut expect = None;
    let mut ip: Option<Ipv4Addr> = None;
    let mut repeats: usize = 1;
    let mut profiles = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .and_then(|v| v.to_str())
                .context("Укажите значение параметра")
        };
        match arg.to_str() {
            Some("--ip") => ip = Some(value()?.parse()?),
            Some("--expect") => {
                let text = value()?;
                ensure!(
                    !text.is_empty() && text.len() <= 1024,
                    "Искомый текст должен занимать от 1 до 1024 байт"
                );
                expect = Some(text.to_owned());
            }
            Some("--repeat") => {
                repeats = value()?.parse()?;
                ensure!(
                    (1..=5).contains(&repeats),
                    "Число повторов должно быть от 1 до 5"
                );
            }
            Some(s) if s.starts_with("--") => bail!("Неизвестный параметр {s}"),
            _ => profiles.push(read_profile(Path::new(arg))?),
        }
    }
    let builtin = profiles.is_empty();
    if builtin {
        profiles = presets(host, port)?;
    }
    let session = live_transport()?;
    let endpoint = session
        .trial
        .as_ref()
        .context("Активная сессия не предоставила фоновый подбор zapret. Нужна сборка с поддержкой zapret-test")?;
    // Pin one IPv4 across every candidate and control for comparable CDN results.
    let ip = match ip {
        Some(ip) => ip,
        None => (host, port)
            .to_socket_addrs()?
            .find_map(|a| match a.ip() {
                std::net::IpAddr::V4(ip) => Some(ip),
                _ => None,
            })
            .context("У сайта нет IPv4-адреса. Можно указать --ip")?,
    };
    let mut entries = vec![json!({"control":true,"attempts":[]})];
    for profile in &profiles {
        let mut entry = json!({"name":profile["name"],"attempts":[]});
        if builtin {
            entry["dpiArguments"] = profile["dpiArguments"].clone();
        }
        entries.push(entry);
    }
    // Interleave control and candidate attempts instead of measuring a whole
    // series for one strategy during a transient outage.
    for _ in 0..repeats {
        for (i, entry) in entries.iter_mut().enumerate() {
            let profile = i.checked_sub(1).map(|n| profiles[n].clone());
            let request = TrialRequest {
                url: url.as_str().to_owned(),
                ip,
                expect: expect.clone(),
                profile,
            };
            let reply = endpoint
                .measure(&request)
                .context("Прервалась связь с тестовым сетевым помощником")?;
            eprintln!(
                "{}",
                json!({"name":entry["name"],"control":i==0,"attempt":reply})
            );
            entry["attempts"].as_array_mut().unwrap().push(reply);
        }
    }
    ensure!(
        live_transport()?.trial.as_ref() == Some(endpoint),
        "Рабочее подключение сменилось во время сравнения. Повторите проверку"
    );
    let (control, candidates) = entries.split_first_mut().expect("control is always first");
    let control_attempts = control["attempts"].as_array().unwrap();
    let control_opened: Vec<bool> = control_attempts
        .iter()
        .map(|r| r["opened"] == true)
        .collect();
    control["successes"] = json!(control_opened.iter().filter(|&&opened| opened).count());
    for candidate in candidates {
        let mut successes = 0;
        let mut successes_with_failed_control = 0;
        for (attempt, &control_ok) in candidate["attempts"]
            .as_array()
            .unwrap()
            .iter()
            .zip(&control_opened)
        {
            if attempt["opened"] == true
                && attempt["matched_sections"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty())
            {
                successes += 1;
                if !control_ok {
                    successes_with_failed_control += 1;
                }
            }
        }
        candidate["successes"] = json!(successes);
        candidate["successes_with_failed_control"] = json!(successes_with_failed_control);
    }
    let passed = entries[1..]
        .iter()
        .any(|r| r["successes"].as_u64() == Some(repeats as u64));
    Ok((
        json!({"mode":"zapret-test","transport":"tcp","http_version":"1.1",
            "strategy_source":if builtin { "bundled" } else { "profile_files" },
            "host":host,"port":port,"ip":ip,"repeats":repeats,"results":entries}),
        passed,
    ))
}
