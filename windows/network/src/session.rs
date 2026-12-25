use crate::ServerRoute;
use crate::{
    profile,
    stage::Stage,
    uplink::{Endpoint, UplinkMonitor},
    validation,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::{BufRead, BufReader, Read, Write},
    mem::size_of_val,
    net::Ipv4Addr,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::{mpsc, OnceLock},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    NetworkManagement::IpHelper::{GetBestRoute2, MIB_IPFORWARD_ROW2},
    Networking::WinSock::{AF_INET, IN_ADDR, IN_ADDR_0, SOCKADDR_IN, SOCKADDR_INET},
    System::{
        Console::{AllocConsole, GenerateConsoleCtrlEvent, GetConsoleWindow, CTRL_BREAK_EVENT},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        Threading::{GetCurrentProcess, CREATE_NEW_PROCESS_GROUP},
    },
    UI::WindowsAndMessaging::{ShowWindow, SW_HIDE},
};

// The dedicated elevated worker owns the only handle. All engines inherit job
// membership atomically at process creation, including any children they spawn.
pub(super) fn contain_worker() -> Result<()> {
    static JOB: OnceLock<OwnedHandle> = OnceLock::new();
    if JOB.get().is_some() {
        return Ok(());
    }
    unsafe {
        // Share a hidden console with both engine process groups so an ordinary
        // disconnect can deliver Ctrl+Break and let Wintun release its adapter.
        if AllocConsole() != 0 {
            ShowWindow(GetConsoleWindow(), SW_HIDE);
        }
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        ensure!(
            !handle.is_null(),
            "Не удалось создать задание для сетевых процессов"
        );
        let job = OwnedHandle::from_raw_handle(handle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) == 0
        {
            return Err(std::io::Error::last_os_error())
                .context("Не удалось изолировать сетевые процессы");
        }
        // start() is called once by each worker, before it launches any engines.
        JOB.set(job).expect("the worker starts one network session");
    }
    Ok(())
}

pub(super) struct Engine {
    name: &'static str,
    child: Child,
}

impl Engine {
    pub(super) fn failure(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(format!("{} завершился ({status})", self.name)),
            Err(err) => Some(format!("Не удалось проверить {}: {err}", self.name)),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_some() {
            return;
        }
        if unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.child.id()) } != 0 {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if self.child.try_wait().ok().flatten().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(40));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn cache_network(interface: u32) -> Option<String> {
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetIfEntry2, MIB_IF_ROW2};
    let mut row = MIB_IF_ROW2 {
        InterfaceIndex: interface,
        ..Default::default()
    };
    // A GUID is associated with the network, unlike an adapter name or a DHCP address.
    if unsafe { GetIfEntry2(&mut row) } != 0 {
        return None;
    }
    let id = row.NetworkGuid;
    if id.data1 == 0 && id.data2 == 0 && id.data3 == 0 && id.data4 == [0; 8] {
        return None;
    }
    let digest = Sha256::new()
        .chain_update(b"v2dpi-network-v1")
        .chain_update(id.data1.to_le_bytes())
        .chain_update(id.data2.to_le_bytes())
        .chain_update(id.data3.to_le_bytes())
        .chain_update(id.data4)
        .finalize();
    Some(format!("{digest:x}")[..24].to_owned())
}

pub struct Session {
    cache_network: Option<String>,
    _trial: Option<zapret_core::trial::Service>,
    pub probe: v2dpi_profile::probe::ProbeTransport,
    tunnel: Engine,
    dpi: Option<Engine>,
    broker: zapret_core::WindowsBroker,
    dns: Option<Engine>,
    warp: Option<Engine>,
    telegram_ws: Option<Engine>,
    xray: Option<crate::xray::Client>,
    uplink: UplinkMonitor,
    _stage: Option<Stage>,
}

pub enum SessionError {
    Network(String),
    Other(String),
}

impl SessionError {
    pub fn message(self) -> String {
        match self {
            Self::Network(message) | Self::Other(message) => message,
        }
    }
}

// Mark only failures that a returning uplink or DNS service can resolve.
#[derive(Debug)]
struct NetworkUnavailable;
impl std::fmt::Display for NetworkUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Исходящая сеть недоступна")
    }
}

impl Session {
    pub fn youtube_status(
        &self,
        command: Option<zapret_core::YouTubeCommand>,
    ) -> zapret_core::YouTubeSnapshot {
        if let Some(command) = command {
            self.broker.youtube_retries.apply(command);
        }
        let mut snapshot = self.broker.youtube_retries.snapshot();
        snapshot.network.clone_from(&self.cache_network);
        snapshot
    }

    pub fn active_index(&self) -> Option<usize> {
        self.xray.as_ref().and_then(|x| x.active_index())
    }
    pub fn failure(&mut self) -> Option<String> {
        self.check().map(SessionError::message)
    }
    pub fn check(&mut self) -> Option<SessionError> {
        let engine_error = self
            .tunnel
            .failure()
            .or_else(|| self.dpi.as_mut().and_then(Engine::failure))
            .or_else(|| self.broker.failure())
            .or_else(|| self.xray.as_mut().and_then(|x| x.failure()))
            .or_else(|| self.telegram_ws.as_mut().and_then(Engine::failure))
            .or_else(|| self.warp.as_mut().and_then(Engine::failure))
            .or_else(|| self.dns.as_mut().and_then(Engine::failure));
        // An engine can exit before the next scheduled route check after sleep.
        if let Some(error) = engine_error {
            return Some(match self.uplink.check(Endpoint::current) {
                Some(reason) => SessionError::Network(reason),
                None => SessionError::Other(error),
            });
        }
        self.uplink
            .failure(Instant::now(), Endpoint::current)
            .map(SessionError::Network)
    }
}

// Drain both pipes throughout the session, without forwarding traffic logs or
// credentials to the GUI. Readiness is emitted by each engine after startup.
fn read_logs(stream: impl Read + Send + 'static, marker: &'static str, ready: mpsc::Sender<()>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        let mut notified = false;
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) if !notified && String::from_utf8_lossy(&buf).contains(marker) => {
                    let _ = ready.send(());
                    notified = true;
                }
                Ok(_) => {}
            }
        }
    });
}

pub(super) fn launch(
    network: &Path,
    working_directory: &Path,
    name: &'static str,
    args: &[String],
    config: Option<&[u8]>,
    marker: &'static str,
) -> Result<Engine> {
    let child = Command::new(network.join(name))
        .args(args)
        .current_dir(working_directory)
        .creation_flags(CREATE_NEW_PROCESS_GROUP)
        .stdin(if config.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Не удалось запустить {name}"))?;
    let mut engine = Engine { name, child };
    let (sender, ready) = mpsc::channel();
    read_logs(engine.child.stdout.take().unwrap(), marker, sender.clone());
    read_logs(engine.child.stderr.take().unwrap(), marker, sender);
    if let Some(bytes) = config {
        engine.child.stdin.take().unwrap().write_all(bytes)?;
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(failure) = engine.failure() {
            bail!("{failure}");
        }
        if ready.recv_timeout(Duration::from_millis(100)).is_ok() {
            return Ok(engine);
        }
        ensure!(
            Instant::now() < deadline,
            "{name} не подтвердил готовность за 20 секунд"
        );
    }
}

impl Endpoint {
    pub fn resolve(host: &str, network: &Path) -> Result<Self> {
        let (interface, alias) = crate::probe::physical_interface().context(NetworkUnavailable)?;
        let remote = if let Ok(ip) = host.parse::<Ipv4Addr>() {
            ip
        } else {
            let output = Command::new(network.join("cudy-dns.exe"))
                .args(["--interface", &alias, "--resolve", host])
                .current_dir(network)
                .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .output()
                .context("Не удалось запустить DNS-селектор")?;
            if !output.status.success() {
                return Err(anyhow::anyhow!(
                    "Не удалось определить IPv4-адрес VLESS-сервера"
                ))
                .context(NetworkUnavailable);
            }
            std::str::from_utf8(&output.stdout)?
                .trim()
                .parse::<Ipv4Addr>()
                .context("Неверный IPv4-адрес VLESS")?
        };
        Self::on_interface(interface, alias, remote).context(NetworkUnavailable)
    }

    fn current(remote: Ipv4Addr) -> Result<Self> {
        let (interface, alias) = crate::probe::physical_interface().context(NetworkUnavailable)?;
        Self::on_interface(interface, alias, remote).context(NetworkUnavailable)
    }

    fn on_interface(interface: u32, alias: String, remote: Ipv4Addr) -> Result<Self> {
        let dest = SOCKADDR_INET {
            Ipv4: SOCKADDR_IN {
                sin_family: AF_INET,
                sin_addr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes(remote.octets()),
                    },
                },
                ..Default::default()
            },
        };
        let mut route = MIB_IPFORWARD_ROW2::default();
        let mut best = SOCKADDR_INET::default();
        let status = unsafe {
            GetBestRoute2(
                std::ptr::null(),
                interface,
                std::ptr::null(),
                &dest,
                0,
                &mut route,
                &mut best,
            )
        };
        ensure!(
            status == 0 && unsafe { best.si_family } == AF_INET,
            "Не найден IPv4-маршрут к VLESS-серверу (код {status})"
        );
        let source =
            std::net::Ipv4Addr::from(unsafe { best.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
        ensure!(
            interface != 0 && !source.is_unspecified(),
            "Не удалось определить исходящий интерфейс"
        );
        Ok(Self {
            interface,
            alias,
            remote,
            source,
        })
    }
}

fn start_session(
    uri: &ServerRoute,
    json: &str,
    port: u16,
    app: &Path,
    wireguard: Option<&str>,
) -> Result<Session> {
    let policy = validation::parse(json)?;
    let needs = |tag| {
        v2dpi_profile::transport::uses(
            &policy["routing"],
            &policy["dns"],
            policy["telegramWsFallback"].as_str(),
            tag,
        )
    };
    let route = if matches!(uri, ServerRoute::WithoutServer) || !needs("vless") {
        None
    } else {
        Some(uri.parse()?)
    };
    ensure!(
        port >= 1024 && !(41000..=42023).contains(&port),
        "Недопустимый локальный порт"
    );
    ensure!(
        std::net::TcpListener::bind(("127.0.0.1", port)).is_ok(),
        "Локальный порт {port} занят"
    );

    let network = app.join("network");
    contain_worker()?;
    let endpoint = if let Some(route) = route.as_ref().filter(|r| r.reserves.is_empty()) {
        Endpoint::resolve(&route.first.host, &network)?
    } else {
        // Obtain the physical interface independently of any candidate's DNS or availability.
        Endpoint::current(Ipv4Addr::new(1, 1, 1, 1))?
    };
    let broker = zapret_core::spawn_windows_broker(
        endpoint.interface,
        endpoint.source,
        policy["youtubeStartupRetry"] == true,
        port,
    )?;
    let fast = policy["fastRetry"] == true;
    let xray = match route {
        Some(r) if r.reserves.is_empty() => Some(crate::xray::Client::start(
            r.first.outbound(),
            &endpoint,
            fast,
            &network,
        )?),
        Some(r) => Some(crate::xray::Client::pool(&r, &endpoint, fast, &network)?),
        None => None,
    };
    let vless = xray.as_ref().map_or(0, |x| x.port);
    let needs_dns = v2dpi_profile::dns::uses_local_dns(&policy["dns"]);
    let dns_port = std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port();
    let dns = if needs_dns {
        Some(launch(
            &network,
            &network,
            "cudy-dns.exe",
            &[
                "--interface".into(),
                endpoint.alias.clone(),
                "--port".into(),
                dns_port.to_string(),
            ],
            None,
            "V2DPI DNS ready",
        )?)
    } else {
        None
    };
    let engine_profile = profile::engine_profile(&policy)?;
    let dpi_args = profile::winws_args(&engine_profile, endpoint.interface)?;
    let stage = if dpi_args.is_empty() {
        None
    } else {
        Some(Stage::new(&engine_profile, &network, true)?)
    };
    let dpi = if let Some(files) = &stage {
        Some(launch(
            &network,
            files.path(),
            "winws.exe",
            &dpi_args,
            None,
            "windivert initialized. capture is started.",
        )?)
    } else {
        None
    };
    let mut config = profile::sing_config(&policy, vless, broker.port, dns_port)?;
    let mut warp_port = None;
    let warp = if needs("warp") {
        let local = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let output = Command::new(network.join("cudy-dns.exe"))
            .arg("-warp-config")
            .arg(crate::stage::warp_device()?)
            .args([
                "-dpi-port",
                &broker.port.to_string(),
                "-port",
                &local.to_string(),
            ])
            .stdin(Stdio::null())
            .output()?;
        ensure!(
            output.status.success(),
            "Регистрация WARP: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let engine = launch(
            &network,
            &network,
            "xray.exe",
            &["run".into(), "-c".into(), "stdin:".into()],
            Some(&output.stdout),
            " started",
        )?;
        let exit = config["outbounds"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|o| o["tag"] == "warp")
            .unwrap();
        *exit = v2dpi_profile::transport::outbound("warp", local);
        warp_port = Some(local);
        Some(engine)
    } else {
        None
    };
    let telegram_fallback = v2dpi_profile::transport::telegram_fallback(
        &policy["routing"],
        policy["telegramWsFallback"].as_str(),
    );
    let mut telegram_port = None;
    let telegram_ws = if needs("telegram-ws") {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
        let settings = v2dpi_profile::transport::telegram_config(
            port,
            telegram_fallback,
            broker.port,
            vless,
            warp_port,
        );
        let engine = launch(
            &network,
            &network,
            "cudy-dns.exe",
            &[
                "-telegram-ws".into(),
                "-interface".into(),
                endpoint.alias.clone(),
            ],
            Some(&serde_json::to_vec(&settings)?),
            "V2DPI Telegram ready",
        )?;
        let exit = config["outbounds"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|o| o["tag"] == "telegram-ws")
            .unwrap();
        *exit = v2dpi_profile::transport::outbound("telegram-ws", port);
        telegram_port = Some(port);
        Some(engine)
    } else {
        None
    };
    v2dpi_profile::wireguard::configure(&mut config, wireguard)?;
    let config = serde_json::to_vec(&config)?;
    let tunnel = launch(
        &network,
        &network,
        "sing-box.exe",
        &["run".into(), "-c".into(), "stdin".into()],
        Some(&config),
        "sing-box started",
    )?;
    let trial = crate::trial::start(&endpoint, network.clone()).ok();
    Ok(Session {
        cache_network: cache_network(endpoint.interface),
        probe: v2dpi_profile::probe::ProbeTransport {
            trial: trial.as_ref().map(|s| s.endpoint.clone()),
            interface: endpoint.alias.clone(),
            vless,
            warp: warp_port,
            telegram_ws: telegram_port,
            telegram_fallback: telegram_port.and(telegram_fallback).map(str::to_owned),
            dpi: broker.port,
            dns: needs_dns.then_some(dns_port),
            dpi_policy: Some(v2dpi_profile::probe::dpi_signature(&policy)),
            fast_retry: fast,
        },
        tunnel,
        dpi,
        broker,
        dns,
        xray,
        warp,
        telegram_ws,
        uplink: UplinkMonitor::new(endpoint),
        _stage: stage,
        _trial: trial,
    })
}

/// Call in the dedicated network worker.
pub fn start_profile(uri: &str, json: &str, port: u16, app: &Path) -> Result<Session, String> {
    start_route(&ServerRoute::Single(uri.to_owned()), json, port, app)
}

pub fn start_route(
    uri: &ServerRoute,
    json: &str,
    port: u16,
    app: &Path,
) -> Result<Session, String> {
    try_start_route(uri, json, port, app).map_err(SessionError::message)
}

pub fn try_start_route(
    uri: &ServerRoute,
    json: &str,
    port: u16,
    app: &Path,
) -> Result<Session, SessionError> {
    try_start_with_wireguard(uri, json, port, app, None)
}

pub fn try_start_with_wireguard(
    uri: &ServerRoute,
    json: &str,
    port: u16,
    app: &Path,
    wireguard: Option<&str>,
) -> Result<Session, SessionError> {
    start_session(uri, json, port, app, wireguard).map_err(|e| {
        if e.is::<NetworkUnavailable>() {
            SessionError::Network(format!("{e:#}"))
        } else {
            SessionError::Other(format!("{e:#}"))
        }
    })
}

/// Run in the ordinary UI, without enabling any adapter or loading a driver.
pub fn check_profile(json: &str, app: &Path) -> Result<(), String> {
    fn check(json: &str, app: &Path) -> Result<()> {
        let profile = validation::parse(json)?;
        let network = app.join("network");
        let mut conf = profile::sing_config(&profile, 49880, 49222, 49223)?;
        v2dpi_profile::wireguard::check_outbounds(&mut conf);
        let engine_profile = profile::engine_profile(&profile)?;
        let args = profile::winws_args(&engine_profile, 1)?;
        let mut child = Command::new(network.join("sing-box.exe"))
            .args(["check", "-c", "stdin"])
            .current_dir(&network)
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(&conf)?)?;
        let output = child.wait_with_output()?;
        ensure!(
            output.status.success(),
            "sing-box: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        if !args.is_empty() {
            let stage = Stage::new(&engine_profile, &network, false)?;
            let out = Command::new(network.join("winws.exe"))
                .arg("--dry-run")
                .args(args)
                .current_dir(stage.path())
                .env("__COMPAT_LAYER", "RunAsInvoker")
                .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .output()?;
            ensure!(
                out.status.success(),
                "winws отклонил аргументы DPI: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }
    check(json, app).map_err(|e| format!("{e:#}"))
}
