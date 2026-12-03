use super::*;
use std::{
    collections::{HashSet, VecDeque},
    fs,
    net::IpAddr,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use v2dpi_profile::{subscription::subscription_text, vless::parse_link};

const LIMIT: usize = 450;
const FRESH: u64 = 100;
const POOL: usize = 5;

struct Candidate {
    uri: String,
    name: String,
    remote: bool,
    key: String,
    next: u64,
    observations: VecDeque<(u64, Option<u64>)>,
    since: u64,
    streak: u32,
    failures: u32,
    result: Option<Server>,
    speed_at: u64,
}
impl Candidate {
    fn new(uri: &str, remote: bool) -> Option<Self> {
        let p = parse_link(uri).ok()?;
        if !p.node.is_reality() {
            return None;
        }
        Some(Self {
            uri: uri.into(),
            name: p.name,
            remote,
            key: p.node.identity(),
            next: 0,
            observations: VecDeque::new(),
            since: 0,
            streak: 0,
            failures: 0,
            result: None,
            speed_at: 0,
        })
    }
    fn observe(&mut self, time: u64, sample: Option<Server>) {
        self.observations
            .push_back((time, sample.as_ref().map(|s| s.latency_ms)));
        self.observations
            .retain(|(at, _)| time.saturating_sub(*at) <= 300);
        if let Some(mut server) = sample {
            if server.download_mbps.is_some() || server.upload_mbps.is_some() {
                self.speed_at = time;
            } else if time.saturating_sub(self.speed_at) < 7200 {
                if let Some(old) = &self.result {
                    server.download_mbps = old.download_mbps;
                    server.upload_mbps = old.upload_mbps;
                }
            }
            if self.streak == 0
                || self
                    .result
                    .as_ref()
                    .is_some_and(|s| s.country != server.country)
            {
                self.since = time;
                self.streak = 0;
            }
            self.streak += 1;
            self.failures = 0;
            self.result = Some(server);
            self.next = time + if self.ready(time) { 35 } else { 15 };
        } else {
            self.streak = 0;
            self.failures = (self.failures + 1).min(6);
            self.result = None;
            self.next = time + (30u64 << self.failures);
        }
    }
    fn ready(&self, time: u64) -> bool {
        self.streak >= 3
            && self.result.as_ref().is_some_and(|s| {
                s.checked_at.saturating_sub(self.since) >= 30
                    && time.saturating_sub(s.checked_at) <= FRESH
            })
    }
    fn rank(&self) -> (u64, u64, u64) {
        let mut times: Vec<_> = self.observations.iter().filter_map(|(_, m)| *m).collect();
        times.sort_unstable();
        let count = self.observations.len().max(1) as f64;
        let success = times.len() as f64 / count;
        // Wilson lower bound keeps a short streak from displacing an established server by a few ms.
        let z = 1.96;
        let lower = (success + z * z / (2. * count)
            - z * ((success * (1. - success) + z * z / (4. * count)) / count).sqrt())
            / (1. + z * z / count);
        let speed = self
            .result
            .as_ref()
            .and_then(|s| s.download_mbps)
            .unwrap_or_default();
        (
            ((1. - lower) * 1000.).round() as u64,
            times
                .get((times.len() * 9).div_ceil(10).saturating_sub(1))
                .copied()
                .unwrap_or(u64::MAX),
            u64::MAX - (speed * 1000.) as u64,
        )
    }
}

fn preferred(nodes: &[Candidate], time: u64) -> Vec<&Candidate> {
    let mut ranked: Vec<_> = nodes.iter().filter(|n| n.ready(time)).collect();
    ranked.sort_by_cached_key(|n| n.rank());
    // Prefer independent exit IPs for backups. Keep aliases as a fallback for small pools.
    let mut exits = HashSet::new();
    let (distinct, shared): (Vec<_>, Vec<_>) = ranked.into_iter().partition(|n| {
        n.result
            .as_ref()
            .is_some_and(|s| exits.insert(s.exit_ip.as_str()))
    });
    distinct.into_iter().chain(shared).take(POOL).collect()
}
fn load(s: &Settings, curl: &Path, stop: &AtomicBool) -> (Vec<Candidate>, usize) {
    let feeds: Vec<_> = s
        .sources
        .active()
        .filter(|url| url.starts_with("https://"))
        .collect();
    let mut lists = vec![s
        .sources
        .active()
        .filter(|url| url.starts_with("vless://"))
        .filter_map(|s| Candidate::new(s, false))
        .take(LIMIT)
        .collect::<VecDeque<_>>()];
    let mut failed = 0;
    for chunk in feeds.chunks(4) {
        if stop.load(Ordering::Acquire) {
            break;
        }
        thread::scope(|scope| {
            let jobs: Vec<_> = chunk
                .iter()
                .map(|url| {
                    scope.spawn(move || -> Result<VecDeque<Candidate>> {
                        let (_, bytes) = http::curl(curl, url, None, None, 4 * 1024 * 1024, true)?;
                        let text = subscription_text(&bytes).map_err(anyhow::Error::msg)?;
                        let mut keys = HashSet::new();
                        Ok(text
                            .lines()
                            .map(str::trim)
                            .filter(|s| s.starts_with("vless://"))
                            .filter_map(|s| Candidate::new(s, true))
                            .filter(|n| keys.insert(n.key.clone()))
                            .take(LIMIT)
                            .collect())
                    })
                })
                .collect();
            for job in jobs {
                match job.join() {
                    Ok(Ok(list)) if !list.is_empty() => lists.push(list),
                    _ => failed += 1,
                }
            }
        });
    }
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    while found.len() < LIMIT {
        let mut any = false;
        for list in &mut lists {
            if let Some(n) = list.pop_front() {
                any = true;
                if seen.insert(n.key.clone()) {
                    found.push(n);
                    if found.len() == LIMIT {
                        break;
                    }
                }
            }
        }
        if !any {
            break;
        }
    }
    (found, failed)
}

fn measure(
    n: &Candidate,
    s: &Settings,
    curl: &Path,
    udp: &Path,
    open: &OpenTunnel<'_>,
) -> Result<Server> {
    let mut sample = None;
    open(&parse_link(&n.uri)?.node, n.remote, &mut |port| {
        let start = Instant::now();
        let (_, trace) = http::curl(
            curl,
            "https://www.cloudflare.com/cdn-cgi/trace",
            Some(port),
            None,
            16384,
            false,
        )?;
        let latency_ms = (start.elapsed().as_millis() as u64).max(1);
        let text = std::str::from_utf8(&trace)?;
        let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).unwrap_or("");
        let country = field("loc=");
        let ip: IpAddr = field("ip=").parse()?;
        ensure!(
            country.len() == 2 && country.bytes().all(|b| b.is_ascii_alphabetic()),
            "Неизвестная страна выхода"
        );
        ensure!(
            s.country_codes().next().is_none()
                || s.country_codes().any(|c| c.eq_ignore_ascii_case(country)),
            "Страна не входит в список"
        );
        let (code, body) = http::curl(
            curl,
            "https://www.gstatic.com/generate_204",
            Some(port),
            None,
            1024,
            false,
        )?;
        ensure!(
            code == 204 && body.is_empty(),
            "Не прошла контрольная HTTPS-проверка"
        );
        if s.require_udp {
            let mut cmd = Command::new(udp);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            ensure!(
                cmd.args(["-check-udp", &port.to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()?
                    .success(),
                "UDP недоступен"
            );
        }
        let speed = s.speed_test && n.streak >= 2 && now().saturating_sub(n.speed_at) >= 7200;
        sample = Some(Server {
            download_mbps: if speed {
                http::speed(curl, port, false)
            } else {
                None
            },
            upload_mbps: if speed {
                http::speed(curl, port, true)
            } else {
                None
            },
            uri: n.uri.clone(),
            name: n.name.clone(),
            country: country.into(),
            exit_ip: ip.to_string(),
            latency_ms,
            checked_at: now(),
        });
        Ok(())
    })?;
    sample.context("Проверка прервана")
}

fn snapshot(servers: &[Server], time: u64) -> serde_json::Value {
    use serde_json::json;
    let configs: Vec<_> = servers
        .iter()
        .filter(|s| s.uri.len() <= 8192 && s.checked_at <= time && time - s.checked_at <= FRESH)
        .take(POOL)
        .enumerate()
        .map(|(i, s)| {
            json!({
                "uri": s.uri,
                "role": if i == 0 { "main" } else { "reserve" },
                "checked_at": s.checked_at
            })
        })
        .collect();
    json!({"version":1,"published_at":time,"configs":configs})
}

fn publish(
    s: &Settings,
    servers: &[Server],
    remote: bool,
    curl: &Path,
    open: &OpenTunnel<'_>,
    time: u64,
) -> Result<()> {
    let member = servers
        .first()
        .context("Нет проверенного сервера для публикации")?;
    let value = snapshot(servers, time);
    let count = value["configs"].as_array().map_or(0, Vec::len);
    ensure!(count > 0, "Нет конфигураций, совместимых с Worker");
    let payload = value.to_string();
    ensure!(payload.len() <= 131072, "Список превышает лимит Worker");
    let url = format!("{}/api/snapshot", s.worker.trim().trim_end_matches('/'));
    let node = parse_link(&member.uri)?.node;
    open(&node, remote, &mut |port| {
        let (_, bytes) = http::curl(
            curl,
            &url,
            Some(port),
            Some((&s.write_token, &payload)),
            4096,
            false,
        )?;
        let reply: serde_json::Value = serde_json::from_slice(&bytes)?;
        ensure!(
            reply["ok"] == true && reply["count"].as_u64() == Some(count as u64),
            "Worker отклонил публикацию"
        );
        Ok(())
    })
}

pub(super) fn run(
    s: &Settings,
    curl: &Path,
    udp: &Path,
    data: &Path,
    open: &OpenTunnel<'_>,
    stop: &AtomicBool,
    emit: &dyn Fn(&Report) -> Result<()>,
) -> Result<()> {
    let mut report = Report {
        phase: "Загрузка источников…".into(),
        ..Default::default()
    };
    emit(&report)?;
    let (mut nodes, failed) = load(s, curl, stop);
    report.sources_failed = failed;
    let mut refreshed = now();
    let mut last_emit = 0;
    let guard = data.join("finder-last-publication");
    let mut attempted = fs::read_to_string(&guard)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or_default();
    while !stop.load(Ordering::Acquire) {
        let time = now();
        let mut due: Vec<_> = (0..nodes.len())
            .filter(|&i| nodes[i].next <= time)
            .collect();
        // Confirm and maintain successful candidates before trying the next source entry.
        due.sort_by_key(|&i| (nodes[i].streak == 0, nodes[i].next));
        due.truncate(4);
        let keep_searching = s.continuous || nodes.iter().filter(|n| n.ready(time)).count() < POOL;
        if !keep_searching {
            break;
        }
        report.candidates = nodes.len();
        report.tested = nodes.iter().filter(|n| !n.observations.is_empty()).count();
        if !due.is_empty() {
            let names: Vec<String> = due
                .iter()
                .map(|&i| nodes[i].name.chars().take(64).collect())
                .collect();
            let stage = if due.iter().all(|&i| !nodes[i].observations.is_empty()) {
                "Повторная проверка"
            } else {
                "Проверка"
            };
            report.phase = format!("{stage} · {}", names.join(", "));
            emit(&report)?;
            let results = thread::scope(|scope| {
                let jobs: Vec<_> = due
                    .iter()
                    .map(|&i| {
                        let n = &nodes[i];
                        (i, scope.spawn(move || measure(n, s, curl, udp, open)))
                    })
                    .collect();
                jobs.into_iter()
                    .map(|(i, j)| {
                        (
                            i,
                            j.join()
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("Проверка прервана"))),
                        )
                    })
                    .collect::<Vec<_>>()
            });
            for (i, result) in results {
                if let Err(error) = &result {
                    report.last_failure = format!("{} · {}", nodes[i].name, error);
                }
                if nodes[i].observations.is_empty() {
                    report.tested += 1;
                }
                nodes[i].observe(now(), result.ok());
            }
        }
        let time = now();
        let best = preferred(&nodes, time);
        report.servers = best.iter().filter_map(|n| n.result.clone()).collect();

        if let Some(first) = best
            .first()
            .filter(|_| s.publish && time.saturating_sub(attempted) >= if s.r2 { 45 } else { 120 })
        {
            report.phase = "Публикация подписки…".into();
            emit(&report)?;
            attempted = time;
            report.publication =
                match fs::create_dir_all(data).and_then(|_| fs::write(&guard, time.to_string())) {
                    Err(_) => "Не удалось сохранить время публикации в каталоге V2DPI".into(),
                    Ok(()) => match publish(s, &report.servers, first.remote, curl, open, time) {
                        Ok(()) => "Подписка обновлена".into(),
                        Err(error) => format!("Не удалось обновить подписку. {error}"),
                    },
                };
        }
        report.phase = if nodes.is_empty() {
            "В источниках нет подходящих конфигураций"
        } else if report.tested < nodes.len() {
            "Проверка серверов…"
        } else {
            "Ожидание повторной проверки"
        }
        .into();
        if !due.is_empty() || time.saturating_sub(last_emit) >= 5 {
            emit(&report)?;
            last_emit = time;
        }
        if !s.continuous && nodes.iter().all(|n| n.failures > 0 || n.ready(time)) {
            break;
        }
        if s.continuous && time.saturating_sub(refreshed) >= 900 {
            report.phase = "Обновление источников…".into();
            emit(&report)?;
            let (new, failed) = load(s, curl, stop);
            report.sources_failed = failed;
            refreshed = now();
            let mut old: std::collections::HashMap<_, _> =
                nodes.drain(..).map(|n| (n.key.clone(), n)).collect();
            nodes = new
                .into_iter()
                .map(|n| {
                    if let Some(mut previous) = old.remove(&n.key) {
                        previous.remote = n.remote;
                        previous.uri = n.uri;
                        previous.name = n.name;
                        previous
                    } else {
                        n
                    }
                })
                .collect();
        }
        if due.is_empty() {
            for _ in 0..10 {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    report.done = true;
    report.phase = "Поиск завершён".into();
    emit(&report)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate() -> Candidate {
        Candidate::new("vless://00000000-0000-4000-8000-000000000001@edge.example.com:443?security=reality&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=aabb&sni=example.com",true).unwrap()
    }
    fn success(n: &Candidate, time: u64, country: &str) -> Server {
        Server {
            uri: n.uri.clone(),
            name: n.name.clone(),
            country: country.into(),
            exit_ip: "192.0.2.1".into(),
            latency_ms: 23,
            checked_at: time,
            download_mbps: None,
            upload_mbps: None,
        }
    }
    #[test]
    fn admission_requires_spaced_successes_and_a_stable_exit_country() {
        let mut n = candidate();
        for t in [100, 115, 130] {
            n.observe(t, Some(success(&n, t, "DE")));
            assert_eq!(n.ready(t), t == 130);
        }
        assert!(!n.ready(231));
        n.observe(160, Some(success(&n, 160, "NL")));
        assert!(!n.ready(160));
        n.observe(175, None);
        assert!(!n.ready(176));
        assert!(n.result.is_none());
        for t in [250, 265, 280] {
            n.observe(t, Some(success(&n, t, "NL")));
        }
        assert!(n.ready(280));
    }
    #[test]
    fn prefers_a_proven_primary_and_backups_with_distinct_exits() {
        let mut primary = candidate();
        let mut alias = candidate();
        let mut other = candidate();
        for t in [100, 115, 130, 145] {
            primary.observe(t, Some(success(&primary, t, "DE")));
            if t > 100 {
                alias.observe(t, Some(success(&alias, t, "DE")));
                let mut sample = success(&other, t, "DE");
                sample.exit_ip = "192.0.2.2".into();
                sample.latency_ms = 80;
                other.observe(t, Some(sample));
            }
        }
        let nodes = [alias, other, primary];
        let ranked = preferred(&nodes, 145);
        assert!(std::ptr::eq(ranked[0], &nodes[2]));
        assert!(std::ptr::eq(ranked[1], &nodes[1]));
    }

    #[test]
    fn worker_snapshot_skips_expired_nodes_and_assigns_first_fresh_main() {
        let n = candidate();
        let servers = vec![success(&n, 1, "DE"), success(&n, 151, "DE")];
        let value = snapshot(&servers, 200);
        assert_eq!(value["version"], 1);
        assert_eq!(value["configs"].as_array().unwrap().len(), 1);
        assert_eq!(value["configs"][0]["role"], "main");
        assert_eq!(value["configs"][0]["checked_at"], 151);
        assert!(!value.to_string().contains("Token"));
    }
    #[test]
    fn pasted_candidates_are_deduplicated_and_tls_only_links_are_filtered() {
        let n = candidate();
        let s = Settings {
            sources: serde_json::from_value(serde_json::json!({
                "publicSources": false,
                "sources": format!("{}\n{}#alias\nvless://a@example.com:443?security=tls", n.uri, n.uri)
            })).unwrap(),
            ..Default::default()
        };
        let (nodes, failed) = load(&s, Path::new("unused"), &AtomicBool::new(false));
        assert_eq!((nodes.len(), failed), (1, 0));
        assert!(!nodes[0].remote);
    }
}
