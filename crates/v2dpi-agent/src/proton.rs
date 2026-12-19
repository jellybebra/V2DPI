//! Measure one explicit choice, never changing the running profile. The native
//! settings owner passes credentials only on stdin. The UI only receives metrics.
use super::{bundle, engine, live_transport};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::Read,
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use v2dpi_profile::{transport, wireguard};

fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.stderr(Stdio::null());
    command
}

struct Tunnel(Child);
impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn tunnel(credential: &str, hop: &str, upstream: u16) -> Result<(Tunnel, u16)> {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = socket.local_addr()?.port();
    let tag = format!("wireguard-{hop}");
    let mut cfg = json!({
        "log":{"disabled":true},
        "inbounds":[{"type":"socks","listen":"127.0.0.1","listen_port":port}],
        "outbounds":[transport::outbound(hop,upstream)],
        "route":{"final":tag,"default_domain_resolver":"proton-dns"},
        "dns":{"servers":[{"type":"https","tag":"proton-dns","server":"1.1.1.1",
            "tls":{"server_name":"cloudflare-dns.com"},"detour":tag}],"strategy":"ipv4_only"}
    });
    wireguard::configure(&mut cfg, Some(credential))?;
    ensure!(cfg["endpoints"][0]["tag"] == tag, "Нет маршрута Proton VPN");
    drop(socket);
    let mut tunnel = Tunnel(
        command(engine(&bundle()?))
            .args(["run", "-c", "stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?,
    );
    serde_json::to_writer(tunnel.0.stdin.take().unwrap(), &cfg)?;
    let start = Instant::now();
    loop {
        ensure!(
            tunnel.0.try_wait()?.is_none(),
            "Не удалось запустить проверку Proton VPN"
        );
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return Ok((tunnel, port));
        }
        ensure!(
            start.elapsed() < Duration::from_secs(3),
            "Истекло время запуска проверки"
        );
        thread::sleep(Duration::from_millis(30));
    }
}

fn parse_response(output: &str) -> Value {
    let Some((trace, report)) = output.rsplit_once('\n') else {
        return Value::Null;
    };
    let Some(("200", seconds)) = report.split_once(' ') else {
        return Value::Null;
    };
    let country = trace
        .lines()
        .find_map(|s| s.strip_prefix("loc="))
        .filter(|s| s.len() == 2 && s.bytes().all(|c| c.is_ascii_uppercase()));
    let elapsed = seconds
        .parse::<f64>()
        .ok()
        .filter(|s| (0.0..=15.0).contains(s));
    match (country, elapsed) {
        (Some(country), Some(s)) => {
            json!({"country":country,"ms":(s*1000.).round().max(1.) as u32})
        }
        _ => Value::Null,
    }
}

pub(super) fn run() -> Result<(Value, bool)> {
    let input: Value = serde_json::from_reader(std::io::stdin().take(128 * 1024))
        .ok()
        .context("Не удалось прочитать параметры проверки")?;
    let live = live_transport().context("Включите подключение V2DPI для проверки")?;
    let hop = input["hop"].as_str().unwrap_or_default();
    let port = match hop {
        "vless" => live.vless,
        "warp" => live.warp.unwrap_or(0),
        _ => bail!("Выберите WARP или VLESS"),
    };
    ensure!(
        port != 0,
        "Для проверки нужен активный маршрут через {}",
        hop.to_uppercase()
    );
    let saved = input["previous"].as_str();
    let credential = if input["selection"].is_null() {
        saved
            .context("Выберите файл .conf из Proton VPN")?
            .to_owned()
    } else {
        wireguard::select_proton(saved, &input["selection"])?
    };
    // Two instances with the same WireGuard peer and key would steal each
    // other's session. Use the existing system route for that exact choice.
    let active = input["active"] == hop && saved == Some(credential.as_str());
    let tunnel = if active {
        None
    } else {
        Some(tunnel(&credential, hop, port)?)
    };
    #[cfg(windows)]
    let curl = v2dpi_windows_network::system_curl()?;
    #[cfg(not(windows))]
    let curl = "/usr/bin/curl";
    let mut request = command(curl);
    request.args([
        "--disable",
        "--silent",
        "--ipv4",
        "--proto",
        "=https",
        "--max-time",
        "9",
        "--max-filesize",
        "16384",
        "--write-out",
        "\n%{http_code} %{time_total}",
    ]);
    if let Some((_, listen)) = &tunnel {
        request.args([
            "--noproxy",
            "",
            "--proxy",
            &format!("socks5h://127.0.0.1:{listen}"),
        ]);
    } else {
        request.args(["--noproxy", "*"]);
    }
    let result = request
        .arg("https://chatgpt.com/cdn-cgi/trace")
        .stdin(Stdio::null())
        .output()?;
    drop(tunnel);
    ensure!(
        live_transport().ok().as_ref() == Some(&live),
        "Подключение изменилось. Повторите проверку"
    );
    let metric = if result.status.success() {
        parse_response(&String::from_utf8_lossy(&result.stdout))
    } else {
        Value::Null
    };
    Ok((json!({"metric":metric}), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_successful_chatgpt_trace_counts() {
        assert_eq!(
            parse_response("ip=192.0.2.3\nloc=US\n\n200 0.42836"),
            json!({"country":"US","ms":428})
        );
        for response in [
            "loc=US\n403 0.35",
            "error\n200 0.03",
            "loc=CA\n000 0.4",
            "loc=US\n200 NaN",
            "loc=USA\n200 0.4",
        ] {
            assert!(parse_response(response).is_null());
        }
    }
}
