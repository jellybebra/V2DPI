mod http3;
#[cfg(target_os = "macos")]
mod live;
mod proton;
mod zapret;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tempfile::tempdir;
use url::{Host, Url};
use v2dpi_profile::{
    dns,
    policy::MAX_PROFILE_BYTES,
    probe::{dpi_signature, ProbeTransport},
};

const HELP: &str = include_str!("help.txt");

fn bundle() -> Result<PathBuf> {
    Ok(env::current_exe()?
        .parent()
        .context("Нет папки приложения")?
        .to_owned())
}
fn engine(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.join("network/sing-box.exe")
    } else {
        dir.join("../Resources/network/sing-box")
    }
}
fn read_profile(path: &Path) -> Result<Value> {
    let mut text = String::new();
    File::open(path)?
        .take(MAX_PROFILE_BYTES as u64 + 1)
        .read_to_string(&mut text)?;
    v2dpi_windows_network::validate_profile_for_storage(&text).map_err(anyhow::Error::msg)?;
    Ok(serde_json::from_str(&text)?)
}
fn check(dir: &Path, profile: &Value) -> Result<()> {
    #[cfg(windows)]
    return v2dpi_windows_network::check_profile(&profile.to_string(), dir)
        .map_err(anyhow::Error::msg);
    #[cfg(not(windows))]
    {
        let mut child = Command::new(dir.join("zapret-helper"))
            .arg("--check-profile")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Не найден zapret-helper рядом с v2dpi-agent")?;
        serde_json::to_writer(child.stdin.take().unwrap(), profile)?;
        let result = child.wait_with_output()?;
        if !result.status.success() {
            let response: Value = serde_json::from_slice(&result.stdout).unwrap_or_default();
            anyhow::bail!(
                "{}",
                response["error"]
                    .as_str()
                    .unwrap_or("Ошибка проверки профиля")
            );
        }
        Ok(())
    }
}

fn live_transport() -> Result<ProbeTransport> {
    #[cfg(windows)]
    {
        let directory = env::var_os("V2DPI_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("V2DPI")))
            .context("Нет папки данных V2DPI")?;
        Ok(serde_json::from_reader(
            File::open(directory.join("agent-session.json")).context(
                "Для test нужно активное подключение V2DPI с поддержкой проверки профилей",
            )?,
        )?)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::net::UnixStream;
        let path = PathBuf::from("/var/run/com.jellybebra.zapret-cudy.sock");
        // Debug builds can exercise the real status protocol against a loopback fixture.
        #[cfg(debug_assertions)]
        let path = env::var_os("V2DPI_AGENT_TEST_SOCKET")
            .map(PathBuf::from)
            .unwrap_or(path);
        let mut socket =
            UnixStream::connect(path).context("Для test нужно активное подключение V2DPI")?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.write_all(b"{\"command\":\"status\"}\n")?;
        let mut line = Vec::new();
        BufReader::new(socket.take(4 * 1024 * 1024)).read_until(b'\n', &mut line)?;
        let reply: Value = serde_json::from_slice(&line)?;
        ensure!(reply["running"] == true, "Нет активного подключения V2DPI");
        serde_json::from_value(reply["probe"].clone()).context(
            "Сетевой помощник не поддерживает фоновую проверку. Нужна версия V2DPI с v2dpi-agent",
        )
    }
}

// A single loopback ingress pinned to one destination, with no system route changes.
fn config(req: &ProbeRequest) -> Result<Value> {
    let profile = &req.profile;
    let live = req.transport.as_ref();
    let sink = req.sink;
    let socks = |tag, port| json!({"tag":tag,"type":"socks","server":"127.0.0.1","server_port":port,"version":"5"});
    let mut servers = profile["dns"].clone();
    let mut direct = socks("direct", sink);
    let mut telegram_ws = socks("telegram-ws", sink);
    let mut warp = socks("warp", sink);
    let mut vless = socks("vless", sink);
    let mut dpi = socks("dpi", sink);
    if live.is_some_and(|t| t.vless == 0) {
        dns::without_vless(&mut servers);
    }
    let entries = servers["servers"].as_array_mut().context("dns.servers")?;
    if let Some(t) = live {
        ensure!(
            !t.interface.is_empty() && t.dpi != 0,
            "Некорректный транспорт"
        );
        ensure!(
            t.vless == 0 || profile["fastRetry"] == t.fast_retry,
            "Для сетевого теста fastRetry должен совпадать с активным подключением"
        );
        if dns::uses_local_dns(&profile["dns"]) {
            dns::set_local_dns_port(
                entries,
                t.dns
                    .context("Активное подключение не предоставляет локальный DNS профиля")?,
            );
        }
        for server in entries {
            if server.get("detour").is_none()
                && !server["server"]
                    .as_str()
                    .and_then(|s| s.parse::<IpAddr>().ok())
                    .is_some_and(|ip| ip.is_loopback())
            {
                server["bind_interface"] = json!(t.interface);
            }
        }
        direct = json!({"type":"direct","tag":"direct","bind_interface":t.interface});
        vless = v2dpi_profile::transport::outbound("vless", t.vless);
        let fallback = v2dpi_profile::transport::telegram_fallback(
            &profile["routing"],
            profile["telegramWsFallback"].as_str(),
        );
        let port = t
            .telegram_ws
            .filter(|_| t.telegram_fallback.as_deref() == fallback);
        telegram_ws = v2dpi_profile::transport::outbound("telegram-ws", port.unwrap_or(0));
        warp = v2dpi_profile::transport::outbound("warp", t.warp.unwrap_or(0));
        if t.dpi_policy.as_deref() == Some(&dpi_signature(profile)) {
            dpi = socks("dpi", t.dpi);
        }
    } else {
        for server in entries {
            *server =
                json!({"type":"tcp","tag":server["tag"],"server":"127.0.0.1","server_port":sink});
        }
    }
    // Make the implicit final route observable even when DNS uses the same outbound.
    let mut routing = profile["routing"].clone();
    let fallback = json!({"outbound":routing["final"]});
    routing["rules"]
        .as_array_mut()
        .context("routing.rules")?
        .push(fallback);
    Ok(json!({
        "log":{"level":"debug"}, "route":routing, "dns":servers,
        "inbounds":[{"type":"direct","tag":"tun","listen":"127.0.0.1","listen_port":req.input,
            "network":if req.http3 {"udp"} else {"tcp"},"override_address":req.host,"override_port":req.port}],
        "outbounds":[direct,dpi,vless,warp,telegram_ws]
    }))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ProbeRequest {
    profile: Value,
    host: String,
    port: u16,
    input: u16,
    sink: u16,
    transport: Option<ProbeTransport>,
    #[serde(default)]
    http3: bool,
}

// The parent holds stdin open. If its agent cancels or kills it, EOF also reaps
// sing-box. The time limit bounds a probe even if the caller itself hangs.
fn run_engine() -> Result<()> {
    let mut input = BufReader::new(std::io::stdin());
    let mut line = Vec::new();
    input
        .by_ref()
        .take((MAX_PROFILE_BYTES * 3) as u64)
        .read_until(b'\n', &mut line)?;
    ensure!(line.last() == Some(&b'\n'), "Неполная конфигурация");
    let req: ProbeRequest = serde_json::from_slice(&line)?;
    v2dpi_windows_network::validate_profile_for_storage(&req.profile.to_string())
        .map_err(anyhow::Error::msg)?;
    let config = config(&req)?;
    let mut child = Command::new(engine(&bundle()?))
        .args(["run", "-c", "stdin"])
        .stdin(Stdio::piped())
        .spawn()?;
    let result = serde_json::to_writer(child.stdin.take().unwrap(), &config);
    if result.is_ok() {
        let (done, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = input.read(&mut [0]);
            let _ = done.send(());
        });
        let until = Instant::now() + Duration::from_secs(24);
        while Instant::now() < until {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "sing-box завершился с ошибкой");
                return Ok(());
            }
            if rx.recv_timeout(Duration::from_millis(75)).is_ok() {
                break;
            }
        }
    }
    let _ = child.kill();
    child.wait()?;
    result?;
    Ok(())
}

struct Engine(Child);
impl Drop for Engine {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn log_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn observed<'a>(log: &str, profile: &'a Value) -> (Option<&'a str>, Option<usize>) {
    let rules = profile["routing"]["rules"].as_array().unwrap();
    for line in log.lines() {
        let Some((_, detail)) = line.split_once("router: match[") else {
            continue;
        };
        let Some((id, rule)) = detail.split_once(']') else {
            continue;
        };
        let Some((_, action)) = rule.rsplit_once("=> ") else {
            continue;
        };
        let Ok(i) = id.parse::<usize>() else { continue };
        if action.starts_with("reject") {
            return (Some("reject"), Some(i));
        }
        if action.starts_with("route(") {
            if i == rules.len() {
                return (profile["routing"]["final"].as_str(), None);
            }
            if let Some(tag) = rules.get(i).and_then(|r| r["outbound"].as_str()) {
                return (Some(tag), Some(i));
            }
        }
    }
    (None, None)
}

fn probe(
    profile: &Value,
    target: &str,
    ip: Option<IpAddr>,
    live: Option<&ProbeTransport>,
    http3: bool,
) -> Result<(Value, bool)> {
    let url = Url::parse(target)?;
    ensure!(
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
        "Укажите HTTPS URL без логина и пароля"
    );
    let host = url.host().context("Нет имени сайта")?;
    let destination = ip.map(|v| v.to_string()).unwrap_or_else(|| match host {
        Host::Ipv6(addr) => addr.to_string(),
        _ => host.to_string(),
    });
    let port = url.port_or_known_default().context("Нет порта сайта")?;
    let temp = tempdir()?;
    let logfile = temp.path().join("engine.log");
    let out = File::create(&logfile)?;
    let mut guard = Engine(
        Command::new(env::current_exe()?)
            .arg("__engine")
            .current_dir(temp.path())
            .stdin(Stdio::piped())
            .stdout(out.try_clone()?)
            .stderr(out)
            .spawn()?,
    );
    let sink = TcpListener::bind(("127.0.0.1", 0))?;
    let input = if http3 {
        UdpSocket::bind(("127.0.0.1", 0))?.local_addr()?.port()
    } else {
        TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port()
    };
    let request = ProbeRequest {
        profile: profile.clone(),
        host: destination.clone(),
        port,
        input,
        sink: sink.local_addr()?.port(),
        transport: live.cloned(),
        http3,
    };
    // Close every sink connection immediately. It never dials a destination.
    thread::spawn(move || {
        for conn in sink.incoming() {
            if conn.is_err() {
                break;
            }
        }
    });
    let pipe = guard.0.stdin.as_mut().unwrap();
    serde_json::to_writer(&mut *pipe, &request)?;
    pipe.write_all(b"\n")?;
    pipe.flush()?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let log = log_text(&logfile);
        if log.contains("sing-box started") {
            break;
        }
        if guard.0.try_wait()?.is_some() {
            let last = log.lines().last().unwrap_or("нет ответа");
            let error: Value = serde_json::from_str(last).unwrap_or_default();
            anyhow::bail!("{}", error["error"].as_str().unwrap_or(last));
        }
        ensure!(Instant::now() < until, "sing-box не открыл тестовый порт");
        thread::sleep(Duration::from_millis(25));
    }
    let (status, error) = if http3 {
        let timeout = Duration::from_secs(if live.is_some() { 12 } else { 2 });
        match http3::status(&url, input, timeout) {
            Ok(code) => (Some(code), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        }
    } else {
        tcp_request(&url, input)?
    };
    drop(guard);
    let log = log_text(&logfile);
    let (route, rule) = observed(&log, profile);
    let mut result = json!({"mode":if live.is_some() {"test"} else {"trace"}, "host":host.to_string(),
        "destination":destination,"port":port,"transport":if http3 {"udp"} else {"tcp"},"route":route,"rule_index":rule});
    if http3 {
        result["requested_protocol"] = json!("h3");
        if status.is_some() {
            result["http_version"] = json!("3");
        }
    }
    let success = if let Some(t) = live {
        result["http_status"] = json!(status);
        let ok = error.is_none() && status.is_some() && route.is_some();
        if !ok {
            result["error"] = json!(match route {
                Some("vless") if t.vless == 0 => "Для этого маршрута нужен VLESS-сервер".into(),
                Some("telegram-ws") if t.telegram_ws.is_none() =>
                    "В активном профиле нет маршрута Telegram WebSocket".into(),
                Some("warp") if t.warp.is_none() => "В активном профиле нет туннеля WARP".into(),
                Some("reject") => "Профиль отклонил запрос".to_owned(),
                Some("dpi") if t.dpi_policy.as_deref() != Some(&dpi_signature(profile)) => {
                    if http3 {
                        "Проверка HTTP/3 через dpi требует совпадения параметров zapret с активной сессией".into()
                    } else {
                        "Параметры zapret отличаются от активной сессии. Проверьте новую стратегию командой zapret-test".into()
                    }
                }
                _ => error.unwrap_or_else(|| "Маршрут или HTTP-код не установлен".to_owned()),
            });
        }
        ok
    } else {
        if route.is_none() {
            result["error"] = json!("Маршрут не установлен. Для правил с разрешением адреса используйте test или передайте IP назначения");
        }
        route.is_some()
    };
    Ok((result, success))
}

fn tcp_request(url: &Url, input: u16) -> Result<(Option<u16>, Option<String>)> {
    let host = url.host().context("Нет имени сайта")?;
    let port = url.port_or_known_default().context("Нет порта сайта")?;
    #[cfg(windows)]
    let curl = v2dpi_windows_network::system_curl()?;
    #[cfg(not(windows))]
    let curl = Path::new("/usr/bin/curl");
    let reply = Command::new(curl)
        .args([
            "--disable",
            "--globoff",
            "--proto",
            "=https",
            "--noproxy",
            "*",
            "--connect-to",
            &format!("{host}:{port}:127.0.0.1:{input}"),
            "--silent",
            "--show-error",
            "--max-time",
            "12",
            "--output",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "--write-out",
            "%{http_code}",
            "--url",
            url.as_str(),
        ])
        .output()?;
    let status = String::from_utf8_lossy(&reply.stdout)
        .parse::<u16>()
        .ok()
        .filter(|v| *v != 0);
    let error =
        (!reply.status.success()).then(|| String::from_utf8_lossy(&reply.stderr).trim().to_owned());
    Ok((status, error))
}

fn run() -> Result<(Value, bool)> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let command = args.first().and_then(|s| s.to_str()).unwrap_or("help");
    if matches!(command, "help" | "--help" | "-h" | "context") {
        println!("{HELP}");
        std::process::exit(0);
    }
    if command == "zapret-pick" && args.len() == 2 {
        return zapret::pick(args[1].to_str().context("Укажите домен")?);
    }
    if command == "zapret-test" {
        return zapret::run(&args[1..]);
    }
    #[cfg(target_os = "macos")]
    if command == "live" {
        return live::run(&args[1..]);
    }
    if command == "__proton" {
        return proton::run();
    }
    if command == "__engine" {
        run_engine()?;
        std::process::exit(0);
    }
    ensure!(
        matches!(command, "check" | "trace" | "test"),
        "Неизвестная команда. См. help"
    );
    let http3 = matches!(command, "test" | "trace") && args.last().is_some_and(|s| s == "--http3");
    let args = if http3 {
        &args[..args.len() - 1]
    } else {
        &args[..]
    };
    ensure!(
        if command == "check" {
            args.len() == 2
        } else {
            (3..=4).contains(&args.len())
        },
        "Неверные аргументы. См. help"
    );
    let profile = read_profile(Path::new(&args[1]))?;
    let dir = bundle()?;
    check(&dir, &profile)?;
    if command == "check" {
        return Ok((json!({"valid":true,"name":profile["name"]}), true));
    }
    let live = (command == "test").then(live_transport).transpose()?;
    let ip = args
        .get(3)
        .map(|s| {
            s.to_str()
                .context("Некорректный IP")?
                .parse::<IpAddr>()
                .context("Некорректный IP")
        })
        .transpose()?;
    let result = probe(
        &profile,
        args[2].to_str().context("Некорректный URL")?,
        ip,
        live.as_ref(),
        http3,
    )?;
    if let Some(before) = live {
        ensure!(
            live_transport().ok().as_ref() == Some(&before),
            "Во время проверки активное подключение изменилось. Повторите test"
        );
    }
    Ok(result)
}
fn main() {
    let (value, ok) = run().unwrap_or_else(|e| (json!({"error":format!("{e:#}")}), false));
    println!("{value}");
    if !ok {
        std::process::exit(1);
    }
}
