//! Root helper with a deliberately small local API. Never modifies
//! other PF anchors or unrelated processes. The owned TUN handles system routing.
mod custom;
mod gateway;
mod network;
mod policy;
mod strategies;
mod trial;
use strategies::Selection;
use v2dpi_profile::probe::ProbeTransport;

use anyhow::{anyhow, bail, ensure, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const LABEL: &str = "com.jellybebra.zapret-cudy";
const VERSION: &str = match option_env!("V2DPI_HELPER_REVISION") {
    Some(version) => version,
    None => "development-helper",
};
const INSTALL: &str = "/Library/PrivilegedHelperTools/com.jellybebra.zapret-cudy";
const PLIST: &str = "/Library/LaunchDaemons/com.jellybebra.zapret-cudy.plist";
const SOCKET: &str = "/var/run/com.jellybebra.zapret-cudy.sock";
const WORKER_LOCK: &str = "/var/run/com.jellybebra.zapret-cudy.worker.lock";
const SERVICE_LOCK: &str = "/var/run/com.jellybebra.zapret-cudy.service.lock";
const BROKER_UID: u32 = 60014;
const ENGINE_UID: u32 = 60015;
const GROUP: u32 = 65534;
const PORT_FIRST: u16 = 41000;
const PORT_LAST: u16 = 42023;
const DEFAULT_PORT: u16 = 49956;
const COMMIT: &str = "94c3b5125b4904ce2f6aec0e2197fe17f2fadf14";
const FILES: [&str; 20] = [
    "utunws",
    "ACTIVE_DISCORD_UDP.bin",
    "quic_initial_www_google_com.bin",
    "tls_clienthello_www_google_com.bin",
    "tls_clienthello_4pda_to.bin",
    "tls_clienthello_max_ru.bin",
    "list-general.txt",
    "list-google.txt",
    "list-general-user.txt",
    "list-exclude.txt",
    "list-exclude-user.txt",
    "ipset-all.txt",
    "ipset-exclude.txt",
    "ipset-exclude-user.txt",
    "ipset-any.txt",
    "ipset-none.txt",
    "cloudflare-ipv4.txt",
    "strategies.json",
    "stun.bin",
    "stun2.bin",
];
const YOUTUBE: &str = "youtube.com,youtu.be,youtube-nocookie.com,youtubekids.com,googlevideo.com,ytimg.com,youtubei.googleapis.com,youtube.googleapis.com,youtubeembeddedplayer.googleapis.com,yt3.ggpht.com,yt4.ggpht.com,yt3.googleusercontent.com,ytimg.l.google.com,wide-youtube.l.google.com,youtube-ui.l.google.com,yt-video-upload.l.google.com,jnn-pa.googleapis.com";
// X itself works with the existing fake profile; its media needs multidisorder.
const SOCIAL: &str =
    "instagram.com,cdninstagram.com,igcdn.com,ig.me,fbcdn.net,twitter.com,twimg.com,t.co";
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    wireguard: Option<String>,
    command: String,
    host: Option<String>,
    node: Option<serde_json::Value>,
    port: Option<u16>,
    selection: Option<Selection>,
    #[serde(rename = "networkKey")]
    network_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Response {
    ok: bool,
    running: bool,
    port: u16,
    error: Option<String>,
    version: String,
    #[serde(default)]
    selection: Selection,
    #[serde(rename = "protocolVersion", default)]
    protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    priority_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    probe: Option<ProbeTransport>,
    #[serde(
        default,
        rename = "priorityIndex",
        skip_serializing_if = "Option::is_none"
    )]
    priority_index: Option<usize>,
    #[serde(
        default,
        rename = "youtubeExclusions",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    youtube_exclusions: BTreeMap<String, u8>,
    #[serde(
        default,
        rename = "youtubeStatus",
        skip_serializing_if = "Option::is_none"
    )]
    youtube_status: Option<zapret_core::YouTubeSnapshot>,
    #[serde(
        rename = "networkKey",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    network_key: Option<String>,
    #[serde(
        rename = "networkInterface",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    network_interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    policy: Option<policy::Policy>,
}
impl Response {
    fn stopped(port: u16) -> Self {
        Self {
            ok: true,
            running: false,
            port,
            error: None,
            version: VERSION.into(),
            selection: Selection::default(),
            protocol_version: 32,
            priority_port: None,
            probe: None,
            priority_index: None,
            youtube_exclusions: BTreeMap::new(),
            youtube_status: None,
            network_key: None,
            network_interface: None,
            policy: None,
        }
    }
    fn failure(port: u16, error: impl ToString) -> Self {
        Self {
            ok: false,
            error: Some(error.to_string()),
            ..Self::stopped(port)
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    uid: u32,
}
#[derive(Deserialize)]
struct Manifest {
    commit: String,
    sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Network {
    interface: String,
    source: Ipv4Addr,
    mtu: u32,
    gateway: Ipv4Addr,
    mac: String,
}

impl Network {
    fn key(&self) -> String {
        // DHCP client addresses and AP/BSSID roaming must not change the profile.
        // A different gateway with the same common LAN address must not match it.
        format!(
            "{:x}",
            Sha256::digest(format!("v2dpi-network-v1|{}|{}", self.gateway, self.mac))
        )
    }
}

#[derive(Deserialize)]
struct WorkerInput {
    wireguard: Option<String>,
    #[serde(default)]
    network_key: Option<String>,
    node: Option<network::Route>,
    selection: Selection,
}

fn root_required() -> Result<()> {
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "Administrator rights are required"
    );
    Ok(())
}
fn signals() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe {
            libc::signal(signal, stop_signal as *const () as libc::sighandler_t);
        }
    }
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}
fn valid_port(port: u16) -> Result<()> {
    ensure!(
        port >= 1024 && !(PORT_FIRST..=PORT_LAST).contains(&port),
        "Choose a port from 1024–65535, excluding 41000–42023"
    );
    Ok(())
}
fn validate_interface(name: &str) -> Result<()> {
    ensure!(
        name.starts_with("en")
            && !name[2..].is_empty()
            && name[2..].bytes().all(|b| b.is_ascii_digit()),
        "Physical interface must be enN"
    );
    Ok(())
}

/// All subprocesses use fixed executable paths, no shell, bounded output/time.
fn run(program: &str, args: &[&str], input: Option<&str>) -> Result<(ExitStatus, String, String)> {
    run_bounded(program, args, input, Duration::from_secs(10))
}

// launchd can coalesce a background worker's short sleeps. Wait for the
// kernel to signal child exit so each startup command can proceed immediately.
fn wait_for_command(child: &mut Child, timeout: Duration) -> Result<Option<ExitStatus>> {
    use rustix::event::kqueue::{kevent, kqueue, Event, EventFilter, EventFlags, ProcessEvents};
    use rustix::{io::Errno, process::Pid};

    let deadline = Instant::now() + timeout;
    let queue = kqueue()?;
    let change = Event::new(
        EventFilter::Proc {
            pid: Pid::from_child(child),
            flags: ProcessEvents::EXIT,
        },
        EventFlags::ADD | EventFlags::ONESHOT,
        std::ptr::null_mut(),
    );
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(child.try_wait()?);
        };
        let mut events = [change];
        // SAFETY: this filter references only our unreaped child PID and no fds.
        let result = unsafe { kevent(&queue, &[change], &mut events, Some(remaining)) };
        let error = match result {
            Ok(0) => return Ok(child.try_wait()?),
            Ok(_) if events[0].flags().contains(EventFlags::ERROR) => {
                Errno::from_raw_os_error(events[0].data() as i32)
            }
            Ok(_) => return Ok(Some(child.wait()?)),
            Err(error) => error,
        };
        match error {
            Errno::INTR => continue,
            // A short-lived command can exit before the filter is registered.
            Errno::SRCH => return Ok(Some(child.wait()?)),
            _ => return Err(error.into()),
        }
    }
}

fn run_bounded(
    program: &str,
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
) -> Result<(ExitStatus, String, String)> {
    let mut out = tempfile::tempfile()?;
    let mut err = tempfile::tempfile()?;
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(out.try_clone()?)
        .stderr(err.try_clone()?)
        .spawn()
        .with_context(|| format!("Cannot run {program}"))?;
    let status = (|| -> Result<ExitStatus> {
        if let Some(text) = input {
            child
                .stdin
                .take()
                .context("Missing stdin")?
                .write_all(text.as_bytes())?;
        }
        wait_for_command(&mut child, timeout)?.with_context(|| format!("{program} timed out"))
    })()
    .inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    out.seek(SeekFrom::Start(0))?;
    err.seek(SeekFrom::Start(0))?;
    let mut stdout = String::new();
    let mut stderr = String::new();
    out.take(262144).read_to_string(&mut stdout)?;
    err.take(262144).read_to_string(&mut stderr)?;
    Ok((status, stdout, stderr))
}
fn checked(program: &str, args: &[&str], input: Option<&str>) -> Result<String> {
    let (status, out, err) = run(program, args, input)?;
    ensure!(
        status.success(),
        "{program}: {}",
        err.trim().chars().take(2000).collect::<String>()
    );
    Ok(format!("{out}{err}"))
}

// arp and scutil can differ in case and zero padding. Normalize before comparing
// live networks as well as when deriving the saved profile key.
fn canonical_gateway_mac(mac: &str) -> Option<String> {
    let mut parts = mac.split(':');
    let mut octets = Vec::with_capacity(6);
    for _ in 0..6 {
        let part = parts.next()?;
        if !(1..=2).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        octets.push(format!("{part:0>2}"));
    }
    parts
        .next()
        .is_none()
        .then(|| octets.join(":").to_ascii_lowercase())
}

fn service_gateway_mac(state: &str, interface: &str, gateway: &str) -> Option<String> {
    // Only top-level IPv4 service properties describe this interface and its router.
    let property = |name| {
        state.lines().find_map(|line| {
            let (key, value) = line.strip_prefix("  ")?.split_once(" : ")?;
            (key == name).then_some(value.trim())
        })
    };
    if property("InterfaceName")? != interface
        || property("Router")? != gateway
        || property("ARPResolvedIPAddress")? != gateway
    {
        return None;
    }
    canonical_gateway_mac(property("ARPResolvedHardwareAddress")?)
}

fn gateway_mac(interface: &str, gateway: Ipv4Addr) -> Result<String> {
    let gateway = gateway.to_string();
    let (_, arp, _) = run("/usr/sbin/arp", &["-n", "-i", interface, &gateway], None)?;
    let entry = Regex::new(&format!(r" at (\S+) on {}\b", regex::escape(interface)))?;
    if let Some(mac) = entry
        .captures_iter(&arp)
        .find_map(|found| canonical_gateway_mac(&found[1]))
    {
        return Ok(mac);
    }

    // macOS may hide ARP entries while its IPv4 service still has a resolved router.
    let services = checked(
        "/usr/sbin/scutil",
        &[],
        Some("list State:/Network/Service/.*/IPv4\n"),
    )?;
    let service_key = Regex::new(r"(?m)= (State:/Network/Service/[A-Za-z0-9-]+/IPv4)$")?;
    for key in service_key.captures_iter(&services) {
        let state = checked(
            "/usr/sbin/scutil",
            &[],
            Some(&format!("show {}\n", &key[1])),
        )?;
        if let Some(mac) = service_gateway_mac(&state, interface, &gateway) {
            return Ok(mac);
        }
    }
    bail!("не удалось определить MAC-адрес IPv4-шлюза")
}

fn physical_network(interface: &str) -> Result<Option<Network>> {
    validate_interface(interface)?;
    let info = checked("/sbin/ifconfig", &[interface], None)?;
    if !info.lines().any(|line| line.trim() == "status: active") {
        return Ok(None);
    }
    let source: Ipv4Addr = Regex::new(r"(?m)^\s+inet (\S+)")?
        .captures(&info)
        .context("интерфейсу не назначен IPv4-адрес")?[1]
        .parse()?;
    let mtu = Regex::new(r"(?m)^\S+:.*?\bmtu (\d+)")?
        .captures(&info)
        .context("не удалось определить MTU интерфейса")?[1]
        .parse()?;
    let route = checked(
        "/sbin/route",
        &["-n", "get", "-ifscope", interface, "default"],
        None,
    )
    .context("нет маршрута IPv4 по умолчанию")?;
    let gateway: Ipv4Addr = Regex::new(r"(?m)^\s*gateway: (\S+)")?
        .captures(&route)
        .context("нет IPv4-шлюза")?[1]
        .parse()?;
    ensure!(
        Regex::new(r"(?m)^\s*interface: (\S+)")?
            .captures(&route)
            .is_some_and(|c| &c[1] == interface),
        "маршрут к шлюзу проходит через другой интерфейс"
    );
    let mac = gateway_mac(interface, gateway)?;
    Ok(Some(Network {
        interface: interface.into(),
        source,
        gateway,
        mtu,
        mac,
    }))
}

fn choose_network() -> Result<Network> {
    // SystemConfiguration's physical service order; scoped routes avoid the VPN default.
    let order = checked(
        "/usr/sbin/networksetup",
        &["-listnetworkserviceorder"],
        None,
    )
    .unwrap_or_default();
    let devices = Regex::new(r"Device: (en[0-9]+)")?;
    let service_order: Vec<_> = devices
        .captures_iter(&order)
        .map(|c| c[1].to_owned())
        .collect();
    let present = checked("/sbin/ifconfig", &["-l"], None)?;
    let mut interfaces: Vec<_> = present
        .split_whitespace()
        .filter(|name| validate_interface(name).is_ok())
        .collect();
    interfaces.sort_by_key(|name| {
        service_order
            .iter()
            .position(|device| device == name)
            .unwrap_or(usize::MAX)
    });
    let mut first_error = None;
    for name in interfaces {
        match physical_network(name) {
            Ok(Some(network)) => return Ok(network),
            Ok(None) => continue,
            Err(error) => {
                first_error.get_or_insert_with(|| anyhow!("{name}: {error:#}"));
            }
        }
    }
    Err(first_error.unwrap_or_else(|| {
        anyhow!("Нет активного сетевого подключения. Проверьте Wi-Fi или Ethernet.")
    }))
}

fn assert_unused_uid(uid: u32) -> Result<()> {
    ensure!(
        unsafe { libc::getpwuid(uid) }.is_null(),
        "Reserved UID {uid} belongs to an existing account"
    );
    let uids = checked("/bin/ps", &["-axo", "uid="], None)?;
    ensure!(
        !uids.split_whitespace().any(|u| u == uid.to_string()),
        "Another process uses reserved UID {uid}"
    );
    Ok(())
}
fn choose_utun() -> Result<(u32, String, String)> {
    unused_utun(61..=90)
}
fn unused_utun(units: std::ops::RangeInclusive<u32>) -> Result<(u32, String, String)> {
    let interfaces = checked("/sbin/ifconfig", &["-l"], None)?;
    let addresses = checked("/sbin/ifconfig", &[], None)?;
    for unit in units {
        let name = format!("utun{}", unit - 1);
        if !interfaces.split_whitespace().any(|n| n == name)
            && !addresses.contains(&format!("10.254.{unit}."))
        {
            return Ok((unit, name, format!("10.254.{unit}.2")));
        }
    }
    bail!("No unused private utun slot")
}
fn engine_args(dir: &Path, drop_root: bool) -> Vec<String> {
    let mut args = Vec::new();
    if drop_root {
        args.push(format!("--uid={ENGINE_UID}:{GROUP}"));
    }
    args.extend(
        [
            "--filter-udp=*",
            "--filter-l7=discord,stun",
            "--dpi-desync=fake",
        ]
        .map(String::from),
    );
    for name in ["discord", "stun"] {
        args.push(format!(
            "--dpi-desync-fake-{name}={}",
            dir.join(FILES[1]).display()
        ));
    }
    args.extend(
        [
            "--dpi-desync-repeats=6",
            "--new",
            "--filter-udp=443",
            "--dpi-desync=fake",
            "--dpi-desync-repeats=6",
        ]
        .map(String::from),
    );
    args.push(format!(
        "--dpi-desync-fake-quic={}",
        dir.join(FILES[2]).display()
    ));
    args.extend(["--new", "--filter-tcp=80,443"].map(String::from));
    // Preserve the local profile for HTTP on X. HTTPS is handled by the
    // named Discord/X profile at the start of Selection::args.
    args.extend(
        [
            "--hostlist-domains=x.com",
            "--dpi-desync=fake",
            "--dpi-desync-repeats=12",
            "--dpi-desync-fooling=ts",
        ]
        .map(String::from),
    );
    args.push(format!(
        "--dpi-desync-fake-tls={}",
        dir.join(FILES[3]).display()
    ));
    args.extend(["--new", "--filter-tcp=80,443"].map(String::from));
    args.push(format!("--hostlist-domains={YOUTUBE},{SOCIAL}"));
    args.extend(
        [
            "--dpi-desync=multidisorder",
            "--dpi-desync-split-pos=1,midsld",
            "--new",
            "--filter-tcp=80,443,2053,2083,2087,2096,8443",
            "--dpi-desync=fake",
            "--dpi-desync-repeats=6",
            "--dpi-desync-fooling=ts",
        ]
        .map(String::from),
    );
    args.push(format!(
        "--dpi-desync-fake-tls={}",
        dir.join(FILES[3]).display()
    ));
    args
}

fn read_regular(path: &Path, root_owned: bool, limit: u64) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "Invalid resource {}",
        path.display()
    );
    if root_owned {
        ensure!(
            meta.uid() == 0 && meta.mode() & 0o022 == 0,
            "Resource is not protected: {}",
            path.display()
        );
    }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Resource too large");
    Ok(data)
}
fn resources(dir: &Path, protected: bool) -> Result<Vec<(String, Vec<u8>)>> {
    let manifest_bytes = read_regular(&dir.join("manifest.json"), protected, 65536)?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)?;
    ensure!(manifest.commit == COMMIT, "Unexpected Flowseal revision");
    let mut output = vec![("manifest.json".into(), manifest_bytes)];
    for name in FILES {
        let bytes = read_regular(&dir.join(name), protected, 64 * 1024 * 1024)?;
        let actual = format!("{:x}", Sha256::digest(&bytes));
        ensure!(
            manifest.sha256.get(name) == Some(&actual),
            "Resource integrity check failed: {name}"
        );
        output.push((name.into(), bytes));
    }
    Ok(output)
}
fn protected_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        fs::create_dir(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0,
        "Unsafe directory {}",
        path.display()
    );
    Ok(())
}
fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing parent")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn lock_file(path: &str) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == 0 && meta.mode() & 0o077 == 0,
        "Unsafe lock file"
    );
    ensure!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
        "Another instance is still running"
    );
    Ok(file)
}
fn descriptor_limit() -> Result<()> {
    unsafe {
        let mut limit = std::mem::zeroed::<libc::rlimit>();
        ensure!(
            libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0,
            "Cannot read descriptor limit"
        );
        let target = 8192.min(limit.rlim_max);
        ensure!(target >= 2048, "File descriptor limit is too low");
        if limit.rlim_cur < target {
            limit.rlim_cur = target;
            ensure!(
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0,
                "Cannot increase process descriptor limit"
            );
        }
    }
    Ok(())
}

fn stop_installed_service() -> Result<(File, File)> {
    let service = format!("system/{LABEL}");
    if run("/bin/launchctl", &["print", &service], None)?
        .0
        .success()
    {
        checked("/bin/launchctl", &["bootout", &service], None)?;
    }
    // Wait for the old service/worker to relinquish its resources before update.
    let deadline = Instant::now() + Duration::from_secs(45);
    let locks = loop {
        match (lock_file(SERVICE_LOCK), lock_file(WORKER_LOCK)) {
            (Ok(a), Ok(b)) => break (a, b),
            _ if Instant::now() < deadline => thread::sleep(Duration::from_millis(100)),
            _ => bail!("Previous helper has not finished stopping; retry the installation"),
        }
    };
    Ok(locks)
}

fn install(owner: u32, source: &Path) -> Result<()> {
    root_required()?;
    ensure!((501..60000).contains(&owner), "Invalid desktop user UID");
    ensure!(
        !unsafe { libc::getpwuid(owner) }.is_null(),
        "Desktop user does not exist"
    );
    // Read all source files before touching the running installation; no source
    // path is later executed by the daemon or accepted over IPC.
    let mut data = resources(source, false)?;
    for name in ["FLOWSEAL-LICENSE.txt", "THIRD_PARTY_NOTICES.md"] {
        let path = source.join(name);
        if path.exists() {
            data.push((
                name.to_string(),
                read_regular(&path, false, 2 * 1024 * 1024)?,
            ));
        }
    }
    let executable = read_regular(&std::env::current_exe()?, false, 128 * 1024 * 1024)?;
    protected_dir(Path::new("/Library/PrivilegedHelperTools"))?;
    protected_dir(Path::new(INSTALL))?;
    protected_dir(&Path::new(INSTALL).join("engine"))?;
    protected_dir(Path::new("/Library/LaunchDaemons"))?;
    let network_dir = Path::new(INSTALL).join("network");
    protected_dir(&network_dir)?;
    let network_source = source
        .parent()
        .context("Missing resources")?
        .join("network");
    let mut binaries = Vec::new();
    for name in ["cudy-dns", "system-dns", "xray", "sing-box"] {
        binaries.push((
            name,
            read_regular(&network_source.join(name), false, 280 * 1024 * 1024)?,
        ));
    }
    let (_service_lock, _worker_lock) = stop_installed_service()?;
    atomic_write(
        &Path::new(INSTALL).join("zapret-helper"),
        &executable,
        0o755,
    )?;
    for (name, bytes) in binaries {
        atomic_write(&network_dir.join(name), &bytes, 0o755)?;
    }
    for (name, bytes) in data {
        atomic_write(
            &Path::new(INSTALL).join("engine").join(&name),
            &bytes,
            if name == "utunws" { 0o755 } else { 0o644 },
        )?;
    }
    atomic_write(
        &Path::new(INSTALL).join("owner.json"),
        &serde_json::to_vec(&Owner { uid: owner })?,
        0o600,
    )?;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{INSTALL}/zapret-helper</string><string>--serve</string></array>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
<key>ThrottleInterval</key><integer>5</integer>
<key>ProcessType</key><string>Standard</string>
<key>ExitTimeOut</key><integer>60</integer>
<key>Umask</key><integer>63</integer>
</dict></plist>
"#
    );
    atomic_write(Path::new(PLIST), plist.as_bytes(), 0o644)?;
    drop(_service_lock);
    drop(_worker_lock);
    checked("/bin/launchctl", &["bootstrap", "system", PLIST], None)?;
    println!(
        "{}",
        serde_json::to_string(&Response::stopped(DEFAULT_PORT))?
    );
    Ok(())
}

fn uninstall() -> Result<()> {
    root_required()?;
    // These are the app's fixed root-owned paths, never paths supplied by IPC.
    let metadata = fs::symlink_metadata(INSTALL).context("Helper is not installed")?;
    ensure!(
        metadata.is_dir() && metadata.uid() == 0 && metadata.mode() & 0o022 == 0,
        "Unsafe installation directory"
    );
    let owner: Owner = serde_json::from_slice(&read_regular(
        &Path::new(INSTALL).join("owner.json"),
        true,
        1024,
    )?)?;
    let (_service_lock, _worker_lock) = stop_installed_service()?;
    if let Ok(meta) = fs::symlink_metadata(SOCKET) {
        ensure!(
            meta.file_type().is_socket() && (meta.uid() == owner.uid || meta.uid() == 0),
            "Unexpected socket object"
        );
        fs::remove_file(SOCKET)?;
    }
    if Path::new(PLIST).exists() {
        read_regular(Path::new(PLIST), true, 65536)?;
        fs::remove_file(PLIST)?;
    }
    // remove_dir_all does not follow directory symlinks; the verified parent
    // is writable only by root. No user's app/settings directory is touched.
    fs::remove_dir_all(INSTALL)?;
    fs::remove_file(WORKER_LOCK)?;
    fs::remove_file(SERVICE_LOCK)?;
    println!(
        "{}",
        serde_json::to_string(&Response::stopped(DEFAULT_PORT))?
    );
    Ok(())
}

struct Runtime {
    trial: Option<zapret_core::trial::Service>,
    probe: Option<ProbeTransport>,
    priority: Option<Child>,
    priority_port: Option<u16>,
    system_dns: Option<Child>,
    dns: Option<Child>,
    xray: Option<Child>,
    warp: Option<Child>,
    telegram_ws: Option<Child>,
    tun: Option<Child>,
    engine: Option<Child>,
    broker: Option<Child>,
}
impl Runtime {
    fn new() -> Self {
        Self {
            trial: None,
            priority: None,
            priority_port: None,
            probe: None,
            system_dns: None,
            dns: None,
            xray: None,
            warp: None,
            telegram_ws: None,
            tun: None,
            engine: None,
            broker: None,
        }
    }
    fn children_alive(&mut self) -> Result<()> {
        for child in [
            &mut self.priority,
            &mut self.system_dns,
            &mut self.tun,
            &mut self.dns,
            &mut self.xray,
            &mut self.warp,
            &mut self.telegram_ws,
            &mut self.engine,
            &mut self.broker,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(child.try_wait()?.is_none(), "Proxy or packet engine exited");
        }
        Ok(())
    }
    fn cleanup(&mut self) {
        self.trial.take();
        for child in [
            &mut self.priority,
            &mut self.system_dns,
            &mut self.tun,
            &mut self.xray,
            &mut self.warp,
            &mut self.telegram_ws,
            &mut self.dns,
            &mut self.broker,
            &mut self.engine,
        ] {
            if let Some(mut owned) = child.take() {
                stop_child(&mut owned);
            }
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.cleanup();
    }
}
fn stop_child(child: &mut Child) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    // Child ownership (unreaped PID) prevents accidentally signalling a reused PID.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        thread::sleep(Duration::from_millis(30));
    }
    let _ = child.kill();
    let _ = child.wait();
}
fn lifetime_alive(raw_fd: i32) -> bool {
    let mut fd = libc::pollfd {
        fd: raw_fd,
        events: libc::POLLIN | libc::POLLHUP,
        revents: 0,
    };
    let n = unsafe { libc::poll(&mut fd, 1, 0) };
    if n < 0 {
        return false;
    }
    if n == 0 {
        return true;
    }
    let mut byte = [0u8];
    // The broker reads commands on this same private socket after startup.
    // Peeking must never steal a byte, even if the broker just consumed it.
    let read = unsafe {
        libc::recv(
            raw_fd,
            byte.as_mut_ptr().cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    read > 0
        || (read < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock)
}
fn parent_alive() -> bool {
    lifetime_alive(0)
}
fn interrupted() -> Result<()> {
    ensure!(
        !STOP.load(Ordering::SeqCst) && parent_alive(),
        "Stopped by app"
    );
    Ok(())
}

fn preflight(
    port: u16,
    directory: &Path,
    protected: bool,
    selection: &Selection,
) -> Result<Network> {
    valid_port(port)?;
    resources(directory, protected)?;
    assert_unused_uid(BROKER_UID)?;
    assert_unused_uid(ENGINE_UID)?;
    let _listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).context("Proxy port is already occupied")?;
    let network = choose_network()?;
    // Pool ports are independently acquired by the broker; require some room,
    // not every port (recent stopped connections can still be in TIME_WAIT).
    let mut free = 0;
    for port in PORT_FIRST..=PORT_LAST {
        if TcpListener::bind((network.source, port)).is_ok()
            && UdpSocket::bind((network.source, port)).is_ok()
        {
            free += 1;
        }
    }
    ensure!(free >= 64, "Too few free source ports for the proxy");
    let mut args = selection
        .for_network(&network.key())
        .args(directory, false)?;
    args.push("--dry-run".into());
    checked(
        directory
            .join("utunws")
            .to_str()
            .context("Invalid engine path")?,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        None,
    )?;
    Ok(network)
}

fn worker(
    port: u16,
    selection: Selection,
    node: Option<network::Route>,
    capture: bool,
    expected_network: Option<String>,
    wireguard: Option<&str>,
) -> Result<()> {
    root_required()?;
    signals();
    descriptor_limit()?;
    let _lock = lock_file(WORKER_LOCK)?;
    let original = Path::new(INSTALL).join("engine");
    resources(&original, true)?;
    let custom_stage = tempfile::Builder::new()
        .prefix("v2dpi-config-")
        .tempdir_in("/var/run")?;
    fs::set_permissions(custom_stage.path(), fs::Permissions::from_mode(0o755))?;
    let directory = if let Some(custom) = &selection.custom {
        let dir = custom_stage.path().join("engine");
        custom.prepare(&original, &dir)?;
        dir
    } else {
        original
    };
    if capture {
        network::check_tun()?;
    }
    let mut network = preflight(port, &directory, true, &selection)?;
    ensure!(
        expected_network
            .as_ref()
            .is_none_or(|key| *key == network.key()),
        "Сеть изменилась перед запуском конфигурации"
    );
    let effective_selection = selection.for_network(&network.key());
    let rules = selection
        .profile(&network.key())
        .map(|p| p.rules.as_slice())
        .unwrap_or(&[]);
    let (unit, utun, peer) = choose_utun()?;
    let stage = tempfile::Builder::new()
        .prefix("zapret-local-app-")
        .tempdir_in("/var/run")?;
    fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o755))?;
    let mut runtime = Runtime::new();
    interrupted()?;
    let log = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(stage.path().join("engine.log"))?;
    let (control, engine_control) = gateway::channel()?;
    let mut command = Command::new(directory.join("utunws"));
    command
        .args(effective_selection.args(&directory, true)?)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("ZAPRET_IFACE", &network.interface)
        .env("ZAPRET_GATEWAY_MAC", &network.mac)
        .env("ZAPRET_UTUN_UNIT", unit.to_string())
        .env("ZAPRET_GATEWAY_CONTROL", "1")
        .stdin(Stdio::from(OwnedFd::from(engine_control)))
        .stdout(log.try_clone()?)
        .stderr(log);
    // Keep children in the launchd job's process group. If macOS eventually
    // force-stops the job, no detached packet engine/broker survives it.
    runtime.engine = Some(command.spawn()?);
    let mut present = false;
    for _ in 0..50 {
        interrupted()?;
        runtime.children_alive()?;
        if run("/sbin/ifconfig", &[&utun], None)?.0.success() {
            present = true;
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    ensure!(present, "The engine did not create its private utun");
    // Route at socket creation so Darwin segments TCP for utun. Redirecting
    // Wi-Fi TSO packets later in PF can drop the start of a large ClientHello.
    // Use the LAN source for replies and let the engine emit on the physical link.
    let source = network.source.to_string();
    checked(
        "/sbin/ifconfig",
        &[
            &utun,
            &source,
            &peer,
            "netmask",
            "255.255.255.255",
            "mtu",
            &network.mtu.to_string(),
            "up",
        ],
        None,
    )?;
    // This route is scoped to the engine interface and disappears with it.
    checked(
        "/sbin/route",
        &["-n", "add", "-inet", "-ifscope", &utun, "default", &peer],
        None,
    )?;
    interrupted()?;
    let log = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(stage.path().join("broker.log"))?;
    let mut command = Command::new(Path::new(INSTALL).join("zapret-helper"));
    command
        .args([
            "--broker",
            "--interface",
            &utun,
            "--source-ip",
            &network.source.to_string(),
            "--port",
            &port.to_string(),
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // Keep children in the launchd job's process group. If macOS eventually
    // force-stops the job, no detached packet engine/broker survives it.
    if effective_selection
        .custom
        .as_ref()
        .is_some_and(|p| p.youtube_startup_retry)
    {
        command.arg("--youtube-startup-retry");
        if capture {
            command
                .arg("--cache-control")
                .env("V2DPI_CACHE_NETWORK", &network.key()[..24])
                .stdin(Stdio::inherit());
        }
    }
    runtime.broker = Some(command.spawn()?);
    let mut ready = false;
    for _ in 0..50 {
        interrupted()?;
        runtime.children_alive()?;
        if let Ok(mut stream) =
            TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(150))
        {
            stream.set_read_timeout(Some(Duration::from_millis(300)))?;
            stream.set_write_timeout(Some(Duration::from_millis(300)))?;
            let mut answer = [0; 2];
            if stream.write_all(&[5, 1, 0]).is_ok()
                && stream.read_exact(&mut answer).is_ok()
                && answer == [5, 0]
            {
                ready = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    ensure!(ready, "Local SOCKS5 proxy failed its readiness check");
    if capture {
        network::start(
            &mut runtime,
            stage.path(),
            &network,
            port,
            (node.as_ref(), wireguard),
            rules,
            selection.custom.as_ref(),
        )?;
    }
    println!(
        "{}",
        serde_json::to_string(&Response {
            priority_port: runtime.priority_port,
            probe: runtime.probe.clone(),
            running: true,
            ..Response::stopped(port)
        })?
    );
    std::io::stdout().flush()?;
    let mut network_check = Instant::now();
    while !STOP.load(Ordering::SeqCst) && parent_alive() {
        runtime.children_alive()?;
        if network_check.elapsed() >= Duration::from_secs(2) {
            network.refresh_gateway(choose_network()?, &selection, &control)?;
            network_check = Instant::now();
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

struct WorkerProcess {
    probe: Option<ProbeTransport>,
    priority_port: Option<u16>,
    child: Child,
    lifetime: Option<UnixStream>,
    output: BufReader<ChildStdout>,
}
impl WorkerProcess {
    fn start(
        port: u16,
        selection: &Selection,
        node: Option<&network::Route>,
        wireguard: Option<&str>,
        network_key: Option<&str>,
    ) -> Result<Self> {
        let (mut lifetime, worker) = UnixStream::pair()?;
        let mut child = Command::new(Path::new(INSTALL).join("zapret-helper"))
            .args([
                "--worker",
                "--port",
                &port.to_string(),
                "--strategy",
                &selection.strategy,
                "--ipset",
                &selection.ipset,
            ])
            .env_clear()
            .stdin(Stdio::from(OwnedFd::from(worker)))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        serde_json::to_writer(
            &mut lifetime,
            &serde_json::json!({"node":node,"wireguard":wireguard,"selection":selection,"network_key":network_key}),
        )?;
        lifetime.write_all(b"\n")?;
        let output = BufReader::new(child.stdout.take().context("Worker has no output")?);
        let mut own = Self {
            child,
            priority_port: None,
            probe: None,
            lifetime: Some(lifetime),
            output,
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if STOP.load(Ordering::SeqCst) {
                bail!("Helper is stopping");
            }
            let mut pfd = libc::pollfd {
                fd: own.output.get_ref().as_raw_fd(),
                events: libc::POLLIN | libc::POLLHUP,
                revents: 0,
            };
            let available = unsafe { libc::poll(&mut pfd, 1, 100) };
            if available > 0 {
                let mut line = String::new();
                own.output.by_ref().take(1_200_000).read_line(&mut line)?;
                let status: Response = serde_json::from_str(&line)
                    .context("Network helper stopped before becoming ready")?;
                ensure!(
                    status.ok && status.running,
                    "{}",
                    status
                        .error
                        .unwrap_or_else(|| "Network helper did not start".into())
                );
                own.priority_port = status.priority_port;
                own.probe = status.probe;
                return Ok(own);
            }
            ensure!(
                Instant::now() < deadline && own.child.try_wait()?.is_none(),
                "Network helper startup timed out"
            );
        }
    }
    fn caches(
        &self,
        command: Option<zapret_core::YouTubeCommand>,
    ) -> Result<zapret_core::YouTubeSnapshot> {
        let mut stream = self.lifetime.as_ref().context("Broker stopped")?;
        let timeout = Some(Duration::from_millis(150));
        stream.set_write_timeout(timeout)?;
        stream.set_read_timeout(timeout)?;
        let mut request = serde_json::to_vec(&command)?;
        ensure!(request.len() < 160, "Invalid cache command");
        request.push(b'\n');
        stream.write_all(&request)?;
        let mut line = String::new();
        BufReader::new(stream.take(32768)).read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    }

    fn stopped_error(&mut self) -> Option<String> {
        self.child.try_wait().ok().flatten()?;
        let mut rest = String::new();
        let _ = self.output.by_ref().take(8192).read_to_string(&mut rest);
        let error = rest
            .lines()
            .filter_map(|s| serde_json::from_str::<Response>(s).ok())
            .find_map(|r| r.error);
        Some(error.unwrap_or_else(|| "Network helper stopped".into()))
    }
}
impl WorkerProcess {
    fn finish(&mut self) -> Result<()> {
        self.lifetime.take();
        let deadline = Instant::now() + Duration::from_secs(45);
        let status = loop {
            if let Some(status) = self.child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                stop_child(&mut self.child);
                bail!("Network helper exceeded its shutdown deadline; check its cleanup before restarting");
            }
            thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        self.output.by_ref().take(8192).read_to_string(&mut rest)?;
        if let Some(error) = rest
            .lines()
            .filter_map(|line| serde_json::from_str::<Response>(line).ok())
            .find_map(|r| r.error)
        {
            bail!("{error}");
        }
        ensure!(status.success(), "Network helper exited with {status}");
        Ok(())
    }
}
impl Drop for WorkerProcess {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
struct Controller {
    worker: Option<WorkerProcess>,
    owner: Option<u64>,
    status: Response,
}
impl Controller {
    fn new() -> Self {
        Self {
            worker: None,
            owner: None,
            status: Response::stopped(DEFAULT_PORT),
        }
    }
    fn refresh(&mut self) {
        self.status.priority_index = self
            .worker
            .as_ref()
            .and_then(|w| w.priority_port)
            .and_then(v2dpi_profile::priority::active_index);
        if let Some(error) = self.worker.as_mut().and_then(WorkerProcess::stopped_error) {
            self.worker.take();
            self.owner = None;
            self.status = Response::failure(self.status.port, error);
        }
    }
    fn stop(&mut self) {
        let result = self.worker.take().map(|mut worker| worker.finish());
        self.owner = None;
        self.status = match result {
            Some(Err(error)) => Response::failure(self.status.port, format!("{error:#}")),
            _ => Response::stopped(self.status.port),
        };
    }
    fn reject(&self, error: impl ToString) -> Response {
        Response {
            ok: false,
            error: Some(error.to_string()),
            ..self.status.clone()
        }
    }
    fn request(&mut self, session: u64, req: Request) -> Response {
        self.refresh();
        if req.command == "validate" {
            let result = (|| -> Result<()> {
                let selection = req.selection.as_ref().context("Missing configuration")?;
                selection.validate()?;
                valid_port(req.port.unwrap_or(DEFAULT_PORT))?;
                if let Some(node) = req.node.as_ref() {
                    network::Route::import(node)?;
                }
                if let Some(custom) = &selection.custom {
                    custom.check_engines(
                        &Path::new(INSTALL).join("engine"),
                        &Path::new(INSTALL).join("network/sing-box"),
                    )?;
                }
                Ok(())
            })();
            return match result {
                Ok(()) => Response {
                    ok: true,
                    error: None,
                    ..self.status.clone()
                },
                Err(error) => self.reject(error),
            };
        }
        if req.command == "policy" {
            let selection = req.selection.as_ref().unwrap_or(&self.status.selection);
            return match policy::inspect(
                selection,
                req.network_key.as_deref(),
                &Path::new(INSTALL).join("engine"),
            ) {
                Ok(policy) => Response {
                    ok: true,
                    error: None,
                    policy: Some(policy),
                    ..self.status.clone()
                },
                Err(error) => self.reject(error),
            };
        }
        if req.command == "network" {
            return match choose_network() {
                Ok(network) => Response {
                    ok: true,
                    error: None,
                    network_key: Some(network.key()),
                    network_interface: Some(network.interface),
                    ..self.status.clone()
                },
                Err(error) => self.reject(error),
            };
        }
        if matches!(
            req.command.as_str(),
            "status" | "restoreYoutube" | "clearYoutubeHistory" | "clearYoutubeStatistics"
        ) {
            use zapret_core::YouTubeCommand;
            let mut status = self.status.clone();
            let command = match req.command.as_str() {
                "clearYoutubeHistory" => Some(YouTubeCommand::ClearHistory),
                "clearYoutubeStatistics" => Some(YouTubeCommand::ClearStatistics),
                "restoreYoutube" => {
                    let Some(host) = req.host.filter(|s| {
                        s.len() <= 64
                            && s.ends_with(".googlevideo.com")
                            && s.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
                    }) else {
                        return self.reject("Неверное имя кэша YouTube");
                    };
                    Some(YouTubeCommand::Restore { host })
                }
                _ => None,
            };
            let change = command.is_some();
            let worker = self.worker.as_ref().filter(|_| {
                self.owner == Some(session)
                    && self
                        .status
                        .selection
                        .custom
                        .as_ref()
                        .is_some_and(|p| p.youtube_startup_retry)
            });
            match worker.map(|worker| worker.caches(command)) {
                Some(Ok(caches)) => {
                    status.youtube_exclusions = caches.exclusions.clone();
                    status.youtube_status = Some(caches);
                }
                _ if change => return self.reject("Кэши YouTube недоступны для этого подключения"),
                _ => {}
            }
            return status;
        }
        if self.owner.is_some_and(|owner| owner != session) {
            return self.reject("Proxy is controlled by another app connection");
        }
        if req.command == "stop" {
            self.stop();
            return self.status.clone();
        }
        if req.command != "start" {
            return self.reject("Unknown command");
        }
        let selection = req.selection.unwrap_or_default();
        if let Err(e) = selection.validate() {
            return self.reject(e);
        }
        let port = req.port.unwrap_or(DEFAULT_PORT);
        if let Err(e) = valid_port(port) {
            return self.reject(e);
        }
        if let Some(text) = &req.wireguard {
            if let Err(e) = v2dpi_profile::wireguard::validate(text) {
                return self.reject(e);
            }
        }
        if req.wireguard.is_none()
            && self.worker.is_some()
            && self.status.port == port
            && self.status.selection == selection
        {
            return self.status.clone();
        }
        // Check a new port before stopping an existing listener.
        if (self.worker.is_none() || self.status.port != port)
            && TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
        {
            return self.reject("Proxy port is already occupied");
        }
        self.stop();
        if !self.status.ok {
            return self.status.clone();
        }
        let node = match req
            .node
            .as_ref()
            .filter(|node| node.get("serverless") != Some(&serde_json::Value::Bool(true)))
            .map(network::Route::import)
            .transpose()
        {
            Ok(value) => value,
            Err(e) => return self.reject(e),
        };
        match WorkerProcess::start(
            port,
            &selection,
            node.as_ref(),
            req.wireguard.as_deref(),
            req.network_key.as_deref(),
        ) {
            Ok(worker) => {
                let probe = worker.probe.clone();
                self.worker = Some(worker);
                self.owner = Some(session);
                self.status = Response {
                    running: true,
                    probe,
                    selection,
                    ..Response::stopped(port)
                };
                // Include an already selected server in the reply to the Connect button.
                self.refresh();
            }
            Err(error) => self.status = Response::failure(port, format!("{error:#}")),
        }
        self.status.clone()
    }
}

fn peer_uid(stream: &UnixStream) -> Result<u32> {
    let mut uid = 0;
    let mut gid = 0;
    ensure!(
        unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0,
        "Cannot authenticate app connection"
    );
    Ok(uid)
}
fn handle_client(
    mut stream: UnixStream,
    session: u64,
    shared: Arc<Mutex<Controller>>,
) -> Result<()> {
    // Darwin accept inherits O_NONBLOCK from the listener. SO_RCVTIMEO does
    // not make a nonblocking descriptor wait, so EAGAIN would busy-spin.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut pending = Vec::new();
    let mut buffer = [0u8; 1024];
    let result = (|| -> Result<()> {
        while !STOP.load(Ordering::SeqCst) {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => pending.extend_from_slice(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e.into()),
            }
            ensure!(pending.len() <= 1_200_000, "IPC message too large");
            while let Some(index) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<_> = pending.drain(..=index).collect();
                let response = match serde_json::from_slice::<Request>(&line) {
                    Ok(req) => shared
                        .lock()
                        .map_err(|_| anyhow!("Helper lock poisoned"))?
                        .request(session, req),
                    Err(_) => Response::failure(DEFAULT_PORT, "Invalid request"),
                };
                serde_json::to_writer(&mut stream, &response)?;
                stream.write_all(b"\n")?;
            }
        }
        Ok(())
    })();
    if let Ok(mut state) = shared.lock() {
        if state.owner == Some(session) {
            state.stop();
        }
    }
    result
}
fn serve() -> Result<()> {
    root_required()?;
    signals();
    let _lock = lock_file(SERVICE_LOCK)?;
    protected_dir(Path::new(INSTALL))?;
    let owner: Owner = serde_json::from_slice(&read_regular(
        &Path::new(INSTALL).join("owner.json"),
        true,
        1024,
    )?)?;
    ensure!((501..60000).contains(&owner.uid), "Invalid installed owner");
    if let Ok(meta) = fs::symlink_metadata(SOCKET) {
        ensure!(
            meta.file_type().is_socket() && (meta.uid() == owner.uid || meta.uid() == 0),
            "Socket path is occupied by an unexpected object"
        );
        fs::remove_file(SOCKET)?;
    }
    let listener = UnixListener::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o600))?;
    let socket_path = std::ffi::CString::new(SOCKET)?;
    ensure!(
        unsafe { libc::chown(socket_path.as_ptr(), owner.uid, libc::gid_t::MAX) } == 0,
        "Cannot assign app socket owner"
    );
    listener.set_nonblocking(true)?;
    let shared = Arc::new(Mutex::new(Controller::new()));
    let ids = AtomicU64::new(1);
    let mut clients = Vec::new();
    while !STOP.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if peer_uid(&stream)? != owner.uid {
                    continue;
                }
                clients.retain(|t: &thread::JoinHandle<()>| !t.is_finished());
                if clients.len() >= 8 {
                    continue;
                }
                let state = shared.clone();
                let id = ids.fetch_add(1, Ordering::Relaxed);
                clients.push(thread::spawn(move || {
                    let _ = handle_client(stream, id, state);
                }));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(e) => return Err(e.into()),
        }
        if let Ok(mut state) = shared.try_lock() {
            state.refresh();
        }
    }
    if let Ok(mut state) = shared.lock() {
        state.stop();
    }
    drop(listener);
    let _ = fs::remove_file(SOCKET);
    for client in clients {
        let _ = client.join();
    }
    Ok(())
}

// This socket is inherited from the controller. No new listener, state files
// or network access are needed for the connection panel.
fn cache_control(stream: UnixStream, retries: zapret_core::YouTubeRetries) -> Result<()> {
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if reader.by_ref().take(160).read_line(&mut line)? == 0 {
            return Ok(());
        }
        let command = line.strip_suffix('\n').context("Invalid cache command")?;
        if let Some(action) = serde_json::from_str(command)? {
            retries.apply(action);
        }
        let mut snapshot = retries.snapshot();
        snapshot.network = std::env::var("V2DPI_CACHE_NETWORK")
            .ok()
            .filter(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        let mut data = serde_json::to_vec(&snapshot)?;
        data.push(b'\n');
        reader.get_mut().write_all(&data)?;
    }
}

fn broker(
    interface: String,
    source: Ipv4Addr,
    port: u16,
    youtube_startup_retry: bool,
    cache_commands: bool,
) -> Result<()> {
    root_required()?;
    valid_port(port)?;
    ensure!(
        interface
            .strip_prefix("utun")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            || validate_interface(&interface).is_ok(),
        "Invalid broker interface"
    );
    descriptor_limit()?;
    unsafe {
        ensure!(
            libc::setgroups(0, std::ptr::null()) == 0
                && libc::setgid(GROUP) == 0
                && libc::setuid(BROKER_UID) == 0,
            "Cannot drop broker privileges"
        );
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let (shutdown, rx) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("signal handler");
            let mut interrupt =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                    .expect("signal handler");
            tokio::select! { _ = term.recv() => {}, _ = interrupt.recv() => {} }
            let _ = shutdown.send(true);
        });
        let retries = zapret_core::YouTubeRetries::default();
        if cache_commands && youtube_startup_retry {
            let socket = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
            let shared = retries.clone();
            thread::spawn(move || {
                let _ = cache_control(socket, shared);
            });
        }
        zapret_core::serve_with_retries(
            zapret_core::Config {
                youtube_startup_retry,
                interface,
                source_ip: source,
                listen_port: port,
                port_start: PORT_FIRST,
                port_end: PORT_LAST,
            },
            rx,
            retries,
        )
        .await
    })
}
fn value(args: &[String], key: &str) -> Result<Option<String>> {
    if let Some(index) = args.iter().position(|a| a == key) {
        return Ok(Some(
            args.get(index + 1)
                .filter(|s| !s.starts_with("--"))
                .context("Missing option value")?
                .clone(),
        ));
    }
    Ok(None)
}
fn bundled_resources() -> Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .context("Missing executable parent")?
        .join("../Resources/engine"))
}
fn main_inner() -> Result<()> {
    ensure!(cfg!(target_os = "macos"), "V2DPI requires macOS");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port: u16 = value(&args, "--port")?
        .map(|v| v.parse())
        .transpose()?
        .unwrap_or(DEFAULT_PORT);
    let selection = Selection {
        strategy: value(&args, "--strategy")?.unwrap_or_else(|| "local".into()),
        ipset: value(&args, "--ipset")?.unwrap_or_else(|| "cloudflare".into()),
        ..Default::default()
    };
    selection.validate()?;
    match args.first().map(String::as_str) {
        Some("--check-tun") => network::check_tun()?,
        Some("--find-servers") => {
            ensure!(unsafe {libc::geteuid()} != 0, "Поиск запускается от обычного пользователя");
            ensure!(unsafe {libc::setpgid(0,0)}==0, "Не удалось изолировать процесс поиска");
            let data=std::env::var_os("V2DPI_FINDER_DATA").context("Не указана папка настроек")?;
            network::finder(&bundled_resources()?.with_file_name("network"),Path::new(&data))?;
        }
        Some("--check-profile") => {
            ensure!(unsafe {libc::geteuid()} != 0, "Проверка запускается от обычного пользователя");
            let limit = v2dpi_profile::policy::MAX_PROFILE_BYTES;
            let mut input = Vec::new();
            std::io::stdin().take(limit as u64 + 1).read_to_end(&mut input)?;
            ensure!(input.len() <= limit, "Профиль слишком большой");
            let mut profile: serde_json::Value = serde_json::from_slice(&input)?;
            let fields = profile.as_object_mut().context("Нужен объект профиля")?;
            fields.remove("name");
            fields.remove("fastRetry");
            let policy: custom::CustomPolicy = serde_json::from_value(profile)?;
            policy.validate()?;
            let engine = bundled_resources()?;
            policy.check_engines(&engine, &engine.with_file_name("network").join("sing-box"))?;
        }
        Some("--probe-node") => {
            // Keep the temporary helper, Xray and curl in one cancellable group.
            ensure!(unsafe { libc::setpgid(0, 0) } == 0, "Cannot isolate server probe");
            let mut input=Vec::new();
            std::io::stdin().take(16385).read_to_end(&mut input)?;
            ensure!(input.len() <= 16384, "Профиль слишком большой");
            let latency = network::probe_node(&input, &bundled_resources()?.with_file_name("network"))?;
            println!("{}", serde_json::json!({"latency_ms": latency}));
        }
        Some("--version") => println!("{VERSION}"),
        Some("--install") => {
            let uid = value(&args, "--uid")?.context("Missing owner UID")?.parse()?;
            let resources = value(&args, "--resources")?.map(PathBuf::from).unwrap_or(bundled_resources()?);
            install(uid, &resources)?;
        }
        Some("--serve") => serve()?,
        Some("--uninstall") => uninstall()?,
        #[cfg(debug_assertions)]
        Some("--probe-dpi") => worker(port, selection, None, false, None, None)?,
        Some("--worker") => {
            let mut data = String::new();
            std::io::stdin().lock().take(1_200_000).read_line(&mut data)?;
            let input: WorkerInput = serde_json::from_str(&data)?;
            input.selection.validate()?;
            worker(port, input.selection, input.node, true, input.network_key, input.wireguard.as_deref())?
        },
        Some("--broker") => broker(value(&args, "--interface")?.context("Missing interface")?, value(&args, "--source-ip")?.context("Missing source IP")?.parse()?, port, args.iter().any(|a| a == "--youtube-startup-retry"), args.iter().any(|a| a == "--cache-control"))?,
        Some("--check") => {
            let resources = value(&args, "--resources")?.map(PathBuf::from).unwrap_or(bundled_resources()?);
            let net = preflight(port, &resources, false, &selection)?;
            let (_, tun, peer) = choose_utun()?;
            println!("{}", serde_json::json!({"ready":true,"port":port,"network":net,"dpiInterface":tun,"dpiPeer":peer}));
        }
        _ => bail!("Usage: zapret-helper --install --uid UID [--resources DIR] | --uninstall | --check [--port PORT] [--resources DIR] | --version"),
    }
    Ok(())
}
fn main() {
    if let Err(error) = main_inner() {
        let port = std::env::args()
            .collect::<Vec<_>>()
            .windows(2)
            .find(|v| v[0] == "--port")
            .and_then(|v| v[1].parse().ok())
            .unwrap_or(DEFAULT_PORT);
        println!(
            "{}",
            serde_json::to_string(&Response::failure(port, format!("{error:#}"))).unwrap()
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bounded_command_preserves_exit_status_and_output() {
        let (status, out, err) = run(
            "/bin/sh",
            &["-c", "/bin/cat; echo diagnostic >&2; exit 7"],
            Some("input"),
        )
        .unwrap();
        assert_eq!(status.code(), Some(7));
        assert_eq!(out, "input");
        assert_eq!(err, "diagnostic\n");
    }

    #[test]
    fn bounded_command_terminates_and_reaps_on_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let error = run_bounded(
            "/bin/sh",
            &[
                "-c",
                "echo $$ > \"$1\"; exec /bin/sleep 60",
                "sleep",
                pidfile.to_str().unwrap(),
            ],
            None,
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(error.to_string().contains("timed out"));
        let pid = fs::read_to_string(pidfile)
            .unwrap()
            .trim()
            .parse::<i32>()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[test]
    fn ipc_reports_build_version() {
        assert_eq!(Response::stopped(DEFAULT_PORT).version, VERSION);
    }

    #[test]
    fn router_mac_requires_a_matching_interface_and_resolved_gateway() {
        let state = "  InterfaceName : en0\n  Router : 192.0.2.1\n  ARPResolvedIPAddress : 192.0.2.1\n  ARPResolvedHardwareAddress : 02:00:00:00:00:01\n";
        let lookup = |state: &str| service_gateway_mac(state, "en0", "192.0.2.1");
        assert_eq!(lookup(state).as_deref(), Some("02:00:00:00:00:01"));
        let short = state.replace("02:00:00:00:00:01", "2:A:0:0:B:1");
        assert_eq!(lookup(&short).as_deref(), Some("02:0a:00:00:0b:01"));
        for (old, new) in [
            ("en0", "en3"),
            ("Router : 192.0.2.1", "Router : 192.0.2.2"),
            (
                "ARPResolvedIPAddress : 192.0.2.1",
                "ARPResolvedIPAddress : 192.0.2.2",
            ),
            ("02:00:00:00:00:01", "incomplete"),
            ("02:00:00:00:00:01", "2:0:0:0:1"),
            ("02:00:00:00:00:01", "2:0:0:0:0:1:0"),
            ("02:00:00:00:00:01", "2:0:0:0:0:+1"),
            ("  InterfaceName", "    InterfaceName"),
        ] {
            assert_eq!(lookup(&state.replace(old, new)), None);
        }
    }

    #[test]
    fn network_identity_ignores_dhcp_but_distinguishes_gateways() {
        let net = Network {
            interface: "en0".into(),
            source: "192.0.2.4".parse().unwrap(),
            mtu: 1500,
            gateway: "192.0.2.1".parse().unwrap(),
            mac: "02:00:00:00:00:01".into(),
        };
        let mut other = net.clone();
        other.mac = canonical_gateway_mac("2:0:0:0:0:1").unwrap();
        assert_eq!(net, other);
        other.source = "192.0.2.5".parse().unwrap();
        assert_ne!(net, other);
        assert_eq!(net.key(), other.key());
        other.mac = "02:00:00:00:00:02".into();
        assert_ne!(net.key(), other.key());
        other = net.clone();
        other.gateway = "198.51.100.1".parse().unwrap();
        assert_ne!(net.key(), other.key());
    }

    use super::*;
    #[test]
    fn port_validation_preserves_source_pool_and_privileged_ports() {
        for p in [0, 80, 1023, PORT_FIRST, PORT_LAST] {
            assert!(valid_port(p).is_err());
        }
        for p in [1024, 49956, 65535] {
            assert!(valid_port(p).is_ok());
        }
    }
    #[test]
    fn engine_profiles_keep_youtube_and_social_before_discord_fallback() {
        let args = engine_args(Path::new("/engine"), true);
        let yt = args
            .iter()
            .position(|s| s.starts_with("--hostlist-domains=youtube.com,"))
            .unwrap();
        let fallback = args
            .iter()
            .position(|s| s == "--filter-tcp=80,443,2053,2083,2087,2096,8443")
            .unwrap();
        assert!(yt < fallback);
        let x = args
            .iter()
            .position(|s| s == "--hostlist-domains=x.com")
            .unwrap();
        assert!(x < yt);
        assert_eq!(
            &args[x + 1..x + 4],
            &[
                "--dpi-desync=fake",
                "--dpi-desync-repeats=12",
                "--dpi-desync-fooling=ts"
            ]
        );
        let hosts = args[yt].strip_prefix("--hostlist-domains=").unwrap();
        let domains: Vec<_> = hosts.split(',').collect();
        for domain in [
            "youtube.com",
            "instagram.com",
            "cdninstagram.com",
            "fbcdn.net",
            "twimg.com",
        ] {
            assert!(domains.contains(&domain));
        }
        assert!(!domains.contains(&"x.com"));
        assert!(args.contains(&"--dpi-desync=multidisorder".into()));
        assert!(args.contains(&"--filter-l7=discord,stun".into()));
        assert_eq!(args[0], "--uid=60015:65534");
        assert!(!engine_args(Path::new("/engine"), false)
            .iter()
            .any(|a| a.starts_with("--uid=")));
    }
    #[test]
    fn interface_and_ipc_reject_unexpected_inputs() {
        for n in ["utun1", "en", "en0;anything", "en-1", "../en0"] {
            assert!(validate_interface(n).is_err());
        }
        assert!(validate_interface("en0").is_ok());
        assert!(serde_json::from_str::<Request>(
            r#"{"command":"start","port":49949,"program":"/bin/sh"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<Request>(r#"{"command":"start","port":65536}"#).is_err());
    }
    #[test]
    fn resource_verification_rejects_symlinks_and_hash_changes() {
        let d = tempfile::tempdir().unwrap();
        let mut hashes = BTreeMap::new();
        for name in FILES {
            fs::write(d.path().join(name), b"test").unwrap();
            hashes.insert(name, format!("{:x}", Sha256::digest(b"test")));
        }
        fs::write(
            d.path().join("manifest.json"),
            serde_json::to_vec(&serde_json::json!({"commit":COMMIT,"sha256":hashes})).unwrap(),
        )
        .unwrap();
        assert!(resources(d.path(), false).is_ok());
        fs::write(d.path().join("utunws"), b"changed").unwrap();
        assert!(resources(d.path(), false).is_err());
        fs::remove_file(d.path().join("utunws")).unwrap();
        std::os::unix::fs::symlink(d.path().join(FILES[1]), d.path().join("utunws")).unwrap();
        assert!(resources(d.path(), false).is_err());
    }
    #[test]
    fn broker_commands_do_not_get_consumed_by_the_worker() {
        let (mut controller, worker) = UnixStream::pair().unwrap();
        controller
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        controller
            .write_all(
                b"{\"restore\":{\"host\":\"rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com\"}}\nnull\n",
            )
            .unwrap();
        assert!(lifetime_alive(worker.as_raw_fd()));
        let mut first = [0u8; 1];
        assert_eq!(
            unsafe {
                libc::recv(
                    worker.as_raw_fd(),
                    first.as_mut_ptr().cast(),
                    1,
                    libc::MSG_PEEK,
                )
            },
            1
        );
        assert_eq!(first[0], b'{');
        let counters = zapret_core::YouTubeRetries::default();
        let initial = counters.snapshot();
        let handle = thread::spawn(move || cache_control(worker, counters));
        let mut replies = BufReader::new(&controller);
        for _ in 0..2 {
            let mut line = String::new();
            replies.read_line(&mut line).unwrap();
            let reply: zapret_core::YouTubeSnapshot = serde_json::from_str(&line).unwrap();
            assert_eq!(reply, initial);
        }
        drop(controller);
        handle.join().unwrap().unwrap();
    }
    #[test]
    fn lifetime_pipe_detects_parent_death_without_a_process_lookup() {
        let (reader, writer) = UnixStream::pair().unwrap();
        assert!(lifetime_alive(reader.as_raw_fd()));
        drop(writer);
        // A concurrently spawning child can briefly hold a dup between fork
        // and exec. The worker polls repeatedly rather than relying on one tick.
        let deadline = Instant::now() + Duration::from_secs(2);
        while lifetime_alive(reader.as_raw_fd()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!lifetime_alive(reader.as_raw_fd()));
    }
    #[test]
    fn runtime_cleanup_reaps_only_its_owned_children() {
        let mut runtime = Runtime::new();
        runtime.engine = Some(Command::new("/bin/sleep").arg("60").spawn().unwrap());
        runtime.broker = Some(Command::new("/bin/sleep").arg("60").spawn().unwrap());
        let pids = [
            runtime.engine.as_ref().unwrap().id(),
            runtime.broker.as_ref().unwrap().id(),
        ];
        runtime.cleanup();
        assert!(runtime.engine.is_none() && runtime.broker.is_none());
        for pid in pids {
            assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        }
    }
    #[test]
    fn stop_surfaces_worker_cleanup_failure() {
        let message =
            serde_json::to_string(&Response::failure(DEFAULT_PORT, "PF cleanup failed")).unwrap();
        let mut child = Command::new("/usr/bin/printf")
            .args(["%s\n", &message])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut controller = Controller::new();
        controller.worker = Some(WorkerProcess {
            child,
            priority_port: None,
            probe: None,
            lifetime: None,
            output,
        });
        controller.owner = Some(1);
        controller.status.running = true;
        controller.stop();
        assert!(!controller.status.ok);
        assert!(!controller.status.running);
        assert!(controller
            .status
            .error
            .unwrap()
            .contains("PF cleanup failed"));
        assert!(controller.worker.is_none());
    }
    #[test]
    fn accepted_nonblocking_ipc_socket_is_reset_before_waiting() {
        let (mut client, server) = UnixStream::pair().unwrap();
        // Darwin accept inherits O_NONBLOCK from our nonblocking listener.
        server.set_nonblocking(true).unwrap();
        let observed = server.try_clone().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let state = Arc::new(Mutex::new(Controller::new()));
        let handler = thread::spawn(move || handle_client(server, 77, state).unwrap());
        client.write_all(b"{\"command\":\"status\"}\n").unwrap();
        let mut response = String::new();
        BufReader::new(client.try_clone().unwrap())
            .read_line(&mut response)
            .unwrap();
        let flags = unsafe { libc::fcntl(observed.as_raw_fd(), libc::F_GETFL) };
        drop(client);
        handler.join().unwrap();
        assert!(flags >= 0);
        assert_eq!(
            flags & libc::O_NONBLOCK,
            0,
            "idle IPC reads must wait instead of spinning"
        );
    }

    #[test]
    fn another_connection_cannot_stop_or_release_the_owner() {
        let shared = Arc::new(Mutex::new(Controller::new()));
        {
            let mut state = shared.lock().unwrap();
            state.owner = Some(99);
            state.status.running = true;
        }
        let (mut client, server) = UnixStream::pair().unwrap();
        let state = shared.clone();
        let handler = thread::spawn(move || handle_client(server, 44, state).unwrap());
        client.write_all(b"{\"command\":\"stop\"}\n").unwrap();
        let mut response = String::new();
        BufReader::new(client.try_clone().unwrap())
            .read_line(&mut response)
            .unwrap();
        let response: Response = serde_json::from_str(&response).unwrap();
        assert!(!response.ok);
        assert!(response.running);
        drop(client);
        handler.join().unwrap();
        assert_eq!(shared.lock().unwrap().owner, Some(99));
        assert!(shared.lock().unwrap().status.running);
        let (mut client, server) = UnixStream::pair().unwrap();
        let state = shared.clone();
        let handler = thread::spawn(move || handle_client(server, 99, state).unwrap());
        client.write_all(b"{\"command\":\"status\"}\n").unwrap();
        let mut response = String::new();
        BufReader::new(client.try_clone().unwrap())
            .read_line(&mut response)
            .unwrap();
        drop(client);
        handler.join().unwrap();
        assert!(!shared.lock().unwrap().status.running);
        assert_eq!(shared.lock().unwrap().owner, None);
    }
}
