//! An independent utunws with just a scoped host route for the single HTTPS socket.
use super::{checked, custom::CustomPolicy, unused_utun, Network, INSTALL};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{
    ffi::CString,
    fs,
    net::SocketAddrV4,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zapret_core::trial::{Engine, Path as TrialPath, Service};

struct PacketEngine {
    child: Child,
    stage: tempfile::TempDir,
}
impl Engine for PacketEngine {
    fn matched_sections(&self) -> Result<Vec<usize>> {
        zapret_core::trial::read_matches(&self.stage.path().join("matches.log"))
    }
    fn check(&mut self) -> Result<()> {
        ensure!(
            self.child.try_wait()?.is_none(),
            "Тестовый utunws завершился"
        );
        Ok(())
    }
}
impl Drop for PacketEngine {
    fn drop(&mut self) {
        // This disposable process owns only the trial utun/BPF descriptors.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn index(name: &str) -> Result<u32> {
    let n = unsafe { libc::if_nametoindex(CString::new(name)?.as_ptr()) };
    ensure!(n != 0, "Интерфейс {name} исчез");
    Ok(n)
}

pub(super) fn start(net: Network) -> Result<Service> {
    Service::start(net.source, move |profile, _, dst| {
        let Some(profile) = profile else {
            return Ok(TrialPath {
                interface_index: index(&net.interface)?,
                engine: None,
            });
        };
        // Each disposable test engine needs the current next hop.
        let current = super::choose_network()?;
        ensure!(net.same_path(&current), "Network changed before probe");
        start_engine(&current, profile, dst, &Path::new(INSTALL).join("engine"))
    })
}

fn unscoped_route(ip: std::net::Ipv4Addr) -> Result<Vec<String>> {
    let path: Vec<_> = checked("/sbin/route", &["-n", "get", &ip.to_string()], None)?
        .lines()
        .map(str::trim)
        .filter(|s| s.starts_with("gateway:") || s.starts_with("interface:"))
        .map(str::to_owned)
        .collect();
    ensure!(!path.is_empty(), "Нет системного маршрута к сайту");
    Ok(path)
}

fn start_engine(
    net: &Network,
    profile: &Value,
    dst: SocketAddrV4,
    source: &Path,
) -> Result<TrialPath> {
    let custom: CustomPolicy = serde_json::from_value(serde_json::json!({
        "dpiArguments":profile["dpiArguments"], "lists":profile["lists"],
        "routing":profile["routing"], "dns":profile["dns"]
    }))?;
    let stage = tempfile::Builder::new()
        .prefix("v2dpi-trial-")
        .tempdir_in("/var/run")?;
    // Only the packet engine needs to traverse the temporary user lists.
    std::os::unix::fs::chown(stage.path(), None, Some(super::GROUP))?;
    fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o710))?;
    let dir = stage.path().join("engine");
    custom.prepare(source, &dir)?;
    let original_route = unscoped_route(*dst.ip())?;
    let (unit, tun, peer) = unused_utun(101..=120)?;
    let pid_path = stage.path().join("engine.pid");
    let trace = stage.path().join("matches.log");
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&trace)?;
    let child = Command::new(source.join("utunws"))
        .args(custom.args(&dir, true)?)
        .arg(format!("--pidfile={}", pid_path.display()))
        .arg(format!("--debug=@{}", trace.display()))
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("ZAPRET_IFACE", &net.interface)
        .env("ZAPRET_GATEWAY_MAC", &net.mac)
        .env("ZAPRET_UTUN_UNIT", unit.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut engine = PacketEngine { child, stage };
    // utunws opens the exact requested kernel unit. Its pidfile is written
    // after opening BPF, dropping privileges and loading the candidate lists.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        engine.check()?;
        if fs::read_to_string(&pid_path)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            == Some(engine.child.id())
        {
            break;
        }
        if Instant::now() >= deadline {
            bail!("utunws не подтвердил создание {tun}");
        }
        thread::sleep(Duration::from_millis(40));
    }
    let interface_index = index(&tun)?;
    checked(
        "/sbin/ifconfig",
        &[
            &tun,
            &net.source.to_string(),
            &peer,
            "netmask",
            "255.255.255.255",
            "mtu",
            &net.mtu.to_string(),
            "up",
        ],
        None,
    )?;
    let ip = dst.ip().to_string();
    checked(
        "/sbin/route",
        &["-n", "add", "-inet", "-host", &ip, "-ifscope", &tun, &peer],
        None,
    )
    .context("Не удалось создать маршрут пробы")?;
    engine.check()?;
    ensure!(
        unscoped_route(*dst.ip())? == original_route,
        "При создании тестового интерфейса изменился системный маршрут"
    );
    Ok(TrialPath {
        interface_index,
        engine: Some(Box::new(engine)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::ToSocketAddrs;
    use v2dpi_profile::probe::TrialRequest;

    #[test]
    #[ignore = "uses a separate real utunws, requires macOS administrator and network"]
    fn live_isolated_zapret_https() -> Result<()> {
        super::super::root_required()?;
        let source = Path::new(INSTALL).join("engine");
        super::super::resources(&source, true)?;
        let ip = ("example.com", 443)
            .to_socket_addrs()?
            .find_map(|s| match s.ip() {
                std::net::IpAddr::V4(ip) if v2dpi_finder::public_endpoint(ip) => Some(ip),
                _ => None,
            })
            .context("Нет публичного IPv4 example.com")?;
        let original = unscoped_route(ip)?;
        let net = super::super::choose_network()?;
        let service = start(net.clone())?;
        let profile =
            v2dpi_profile::bundled::profile("youtube-3ggl-direct").expect("bundled mixed template");
        let mut req = TrialRequest {
            url: "https://example.com/".into(),
            ip,
            expect: Some("Example Domain".into()),
            profile: None,
            tls_timeout_secs: None,
        };
        let control = service.endpoint.measure(&req)?;
        println!("Control: {control}");
        let mut opened = false;
        for mode in ["multisplit", "multidisorder"] {
            let mut candidate = profile.clone();
            candidate["dpiArguments"] = serde_json::json!([
                "--filter-tcp=443",
                "--hostlist-domains=^example.com",
                format!("--dpi-desync={mode}"),
                "--dpi-desync-split-pos=1"
            ]);
            req.profile = Some(candidate);
            let result = service.endpoint.measure(&req)?;
            println!("Isolated {mode}: {result}");
            ensure!(
                unscoped_route(ip)? == original && super::super::choose_network()? == net,
                "Изменился исходящий маршрут"
            );
            ensure!(
                result["matched_sections"] == serde_json::json!([1]),
                "{mode} did not match the test traffic: {result}"
            );
            opened |= result["opened"] == true;
        }
        ensure!(opened, "Ни один вариант не загрузил контрольную страницу");
        Ok(())
    }
}
