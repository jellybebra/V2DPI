use super::{live_transport, read_profile};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    net::{Ipv4Addr, ToSocketAddrs},
    path::Path,
};
use url::Url;
use v2dpi_profile::probe::TrialRequest;

use v2dpi_profile::strategies::{presets, strategy_id};

fn tls_timeout(value: &str) -> Result<u8> {
    let seconds = value
        .parse::<u8>()
        .context("Нужно целое число секунд TLS")?;
    ensure!(
        (1..=14).contains(&seconds),
        "Ожидание TLS должно быть от 1 до 14 секунд"
    );
    Ok(seconds)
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
    let mut tls_timeout_secs = None;
    let mut profiles = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .and_then(|v| v.to_str())
                .context("Укажите значение параметра")
        };
        match arg.to_str() {
            Some("--ip") => ip = Some(value()?.parse()?),
            Some("--tls-timeout") => tls_timeout_secs = Some(tls_timeout(value()?)?),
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
    ensure!(
        tls_timeout_secs.is_none() || endpoint.supports_tls_timeout,
        "Для --tls-timeout обновите сетевой помощник V2DPI"
    );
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
                tls_timeout_secs,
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
    let mut result = json!({"mode":"zapret-test","transport":"tcp","http_version":"1.1",
            "strategy_source":if builtin { "bundled" } else { "profile_files" },
            "host":host,"port":port,"ip":ip,"repeats":repeats,"results":entries});
    if let Some(seconds) = tls_timeout_secs {
        result["tls_timeout_secs"] = seconds.into();
    }
    Ok((result, passed))
}

// No redirects, no browsing data and no route changes. A successful control
// or an application-level HTTP denial is not evidence that DPI is involved.
pub(super) fn pick(host: &str) -> Result<(Value, bool)> {
    let url = Url::parse(&format!("https://{host}/"))?;
    ensure!(
        url.host_str() == Some(host)
            && url.domain().is_some()
            && host.contains('.')
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')),
        "Укажите домен"
    );
    let session = live_transport()?;
    let endpoint = session
        .trial
        .as_ref()
        .context("Обновите сетевой помощник V2DPI")?;
    let ip = (host, 443)
        .to_socket_addrs()?
        .find_map(|s| {
            if let std::net::IpAddr::V4(a) = s.ip() {
                Some(a)
            } else {
                None
            }
        })
        .context("Нет IPv4 для сайта")?;
    pick_strategy(host, |profile, seconds| {
        let reply = endpoint.measure(&TrialRequest {
            url: url.as_str().into(),
            ip,
            expect: None,
            tls_timeout_secs: endpoint.supports_tls_timeout.then_some(seconds),
            profile,
        })?;
        ensure!(
            live_transport()?.trial.as_ref() == Some(endpoint),
            "Подключение изменилось. Повторите проверку"
        );
        Ok(reply)
    })
}

fn pick_strategy(
    host: &str,
    mut measure: impl FnMut(Option<Value>, u8) -> Result<Value>,
) -> Result<(Value, bool)> {
    // Give a slow direct connection a longer second chance before proposing a rule.
    // The full HTTP/body budget still applies after TLS in both rounds.
    const SCREEN: u8 = 3;
    const CONFIRM: u8 = 5;
    let control = measure(None, SCREEN)?;
    if control["http_status"].is_number() {
        return Ok((json!({"status":control["http_status"]}), true));
    }
    ensure!(
        control["phase"].is_string(),
        "Не удалось выполнить контрольную проверку"
    );
    let success = |r: &Value| {
        r["opened"] == true
            && r["matched_sections"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty())
    };
    for candidate in presets(host, 443)? {
        let first = measure(Some(candidate.clone()), SCREEN)?;
        if !success(&first) {
            continue;
        }
        let again = measure(None, CONFIRM)?;
        if again["http_status"].is_number() {
            return Ok((json!({"status":again["http_status"]}), true));
        }
        ensure!(
            again["phase"].is_string(),
            "Не удалось повторить контрольную проверку"
        );
        if success(&measure(Some(candidate.clone()), CONFIRM)?) {
            return Ok((
                json!({"strategy":strategy_id(candidate["dpiArguments"].as_array().context("Стратегия")?)}),
                true,
            ));
        }
    }
    Ok((json!({"found":false}), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_probe_timeout_fits_the_whole_request_budget() {
        for value in ["", "-1", "0", "1.5", "15", "300", "3s"] {
            assert!(tls_timeout(value).is_err());
        }
        for seconds in [1, 3, 5, 14] {
            assert_eq!(tls_timeout(&seconds.to_string()).unwrap(), seconds);
        }
    }

    #[test]
    fn picker_confirms_a_match_and_rechecks_direct_with_more_time() {
        let mut calls = vec![];
        let (reply, _) = pick_strategy("example.org", |profile, secs| {
            calls.push((profile.is_some(), secs));
            Ok(match calls.len() {
                1 | 4 => json!({"phase":"tls","opened":false}),
                2 => json!({"opened":true,"matched_sections":[]}),
                _ => json!({"opened":true,"matched_sections":[1]}),
            })
        })
        .unwrap();
        assert!(reply["strategy"].is_string());
        assert_eq!(
            calls,
            [(false, 3), (true, 3), (true, 3), (false, 5), (true, 5)]
        );
    }

    #[test]
    fn picker_never_overrides_an_http_response_even_on_retry() {
        let (reply, _) = pick_strategy("example.org", |profile, secs| {
            Ok(if profile.is_some() {
                json!({"opened":true,"matched_sections":[1]})
            } else if secs == 3 {
                json!({"phase":"tls"})
            } else {
                json!({"http_status":403,"phase":"body"})
            })
        })
        .unwrap();
        assert_eq!(reply, json!({"status":403}));
    }
}
