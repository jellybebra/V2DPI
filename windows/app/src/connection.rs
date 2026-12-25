use super::{machine, service, wide};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::*,
        Services::{SERVICE_RUNNING, SERVICE_STOPPED},
        Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

use v2dpi_windows_network::{ServerRoute, SessionError};

#[derive(Serialize, Deserialize)]
struct Request {
    wireguard: Option<String>,
    uri: ServerRoute,
    profile: String,
    port: u16,
}

impl Request {
    fn validate(&self) -> Result<(), String> {
        if self.port < 1024 {
            return Err("Порт должен быть от 1024 до 65535".into());
        }
        if (41000..=42023).contains(&self.port) {
            return Err("Порты 41000–42023 используются V2DPI".into());
        }
        if !matches!(self.uri, ServerRoute::WithoutServer) {
            self.uri.parse().map_err(|e| e.to_string())?;
        }
        v2dpi_windows_network::validate_profile(&self.profile)
    }
}

#[derive(Serialize, Deserialize)]
pub enum Update {
    Youtube(v2dpi_windows_network::YouTubeSnapshot),
    Connected,
    Recovering,
    Probe(v2dpi_windows_network::ProbeTransport),
    Priority(Option<usize>),
    Changed(Result<(), String>),
    Ended(Result<(), String>),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Change {
    Profile(Request),
    Youtube {
        command: v2dpi_windows_network::YouTubeCommand,
    },
}

pub struct Connection {
    pub events: Receiver<Update>,
    pub stop: Sender<()>,
    changes: Sender<Change>,
}

impl Connection {
    pub fn youtube(&self, command: v2dpi_windows_network::YouTubeCommand) -> Result<(), String> {
        self.changes
            .send(Change::Youtube { command })
            .map_err(|_| "Сетевой помощник завершился".into())
    }

    pub fn reconfigure(
        &self,
        uri: ServerRoute,
        profile: String,
        port: u16,
        wireguard: Option<String>,
    ) -> Result<(), String> {
        self.changes
            .send(Change::Profile(Request {
                uri,
                profile,
                port,
                wireguard,
            }))
            .map_err(|_| "Сетевой помощник завершился".into())
    }
}

const POLL: Duration = Duration::from_millis(80);
// Profile JSON is at most 1 MB; framing a JSON string escapes its quotes
// and newlines. Pipe buffers can stay small because both peers read in parallel.
const MAX_FRAME: usize = 2_100_000;
const PIPE_BUFFER: u32 = 32768;

fn pipe_name(pid: u32) -> String {
    format!(r"\\.\pipe\V2DPI.Connection.{pid}")
}

fn os_error() -> String {
    io::Error::last_os_error().to_string()
}

fn create_pipe(pid: u32) -> Result<File, String> {
    unsafe {
        let h = CreateNamedPipeW(
            wide(pipe_name(pid)).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            PIPE_BUFFER,
            PIPE_BUFFER,
            0,
            null(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(os_error());
        }
        Ok(File::from_raw_handle(h))
    }
}

fn write_frame(pipe: &mut File, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_FRAME {
        return Err("Сообщение слишком длинное".into());
    }
    pipe.write_all(&(bytes.len() as u32).to_le_bytes())
        .and_then(|_| pipe.write_all(bytes))
        .map_err(|e| e.to_string())
}

fn read_frame(pipe: &mut File) -> Result<Vec<u8>, String> {
    let mut size = [0; 4];
    pipe.read_exact(&mut size).map_err(|e| e.to_string())?;
    let size = u32::from_le_bytes(size) as usize;
    if size > MAX_FRAME {
        return Err("Некорректный размер сообщения".into());
    }
    let mut bytes = vec![0; size];
    pipe.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

// Peek is also a liveness check. Windows signals a broken pipe when its peer dies.
fn available(pipe: &File) -> Result<u32, String> {
    let mut size = 0;
    unsafe {
        if PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut size,
            null_mut(),
        ) == 0
        {
            return Err(os_error());
        }
    }
    Ok(size)
}

pub fn connect(
    uri: ServerRoute,
    profile: String,
    port: u16,
    wireguard: Option<String>,
) -> Connection {
    let (updates, events) = mpsc::channel();
    let (stop, interrupt) = mpsc::channel();
    let (changes, pending) = mpsc::channel();
    thread::spawn(move || {
        let end = supervise(
            Request {
                uri,
                profile,
                port,
                wireguard,
            },
            &interrupt,
            &pending,
            &updates,
        );
        let _ = updates.send(Update::Ended(end));
    });
    Connection {
        events,
        stop,
        changes,
    }
}

fn cancelled(interrupt: &Receiver<()>) -> bool {
    !matches!(interrupt.try_recv(), Err(mpsc::TryRecvError::Empty))
}

fn peer_connected(pipe: &File) -> Result<bool, String> {
    unsafe {
        // With PIPE_NOWAIT, success can also mean that the instance just
        // started listening. ERROR_PIPE_CONNECTED confirms a client arrived.
        if ConnectNamedPipe(pipe.as_raw_handle(), null_mut()) != 0 {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(|n| n as u32) {
            Some(ERROR_PIPE_CONNECTED) => Ok(true),
            Some(ERROR_PIPE_LISTENING) => Ok(false),
            _ => Err(error.to_string()),
        }
    }
}

fn supervise(
    request: Request,
    interrupt: &Receiver<()>,
    pending: &Receiver<Change>,
    updates: &Sender<Update>,
) -> Result<(), String> {
    request.validate()?;
    let pid = std::process::id();
    let mut pipe = create_pipe(pid)?;
    machine::worker_for_client()?;
    let service = service::Service::start(pid)?;
    let began = Instant::now();
    unsafe {
        loop {
            if cancelled(interrupt) {
                return Ok(());
            }
            let status = service.status()?;
            if status.dwCurrentState == SERVICE_RUNNING && peer_connected(&pipe)? {
                break;
            }
            if status.dwCurrentState == SERVICE_STOPPED || began.elapsed() > Duration::from_secs(20)
            {
                return Err("Сетевой помощник не подключился".into());
            }
            thread::sleep(POLL);
        }
        let mut actual = 0;
        if GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut actual) == 0
            || actual == 0
            || actual != service.status()?.dwProcessId
        {
            return Err("Не удалось проверить сетевой помощник".into());
        }
        if SetNamedPipeHandleState(pipe.as_raw_handle(), &PIPE_WAIT, null_mut(), null_mut()) == 0 {
            return Err(os_error());
        }
    }
    write_frame(
        &mut pipe,
        &serde_json::to_vec(&request).map_err(|e| e.to_string())?,
    )?;
    // A user-scoped, delete-on-close file lives exactly as long as this worker connection.
    let mut probe_file = None;
    let mut stopping = false;
    let mut ready = false;
    loop {
        if !stopping && cancelled(interrupt) {
            drop(probe_file.take());
            write_frame(&mut pipe, b"stop")?;
            stopping = true;
        }
        if ready && !stopping {
            if let Ok(change) = pending.try_recv() {
                if matches!(change, Change::Profile(_)) {
                    drop(probe_file.take());
                    ready = false;
                }
                write_json(&mut pipe, &change)?;
            }
        }
        match available(&pipe) {
            Ok(n) if n >= 4 => {
                let message = read_frame(&mut pipe)?;
                let update: Update = serde_json::from_slice(&message).map_err(|e| e.to_string())?;
                match update {
                    Update::Ended(result) => return result,
                    Update::Probe(info) => {
                        if !stopping {
                            drop(probe_file.take());
                            probe_file = publish_probe(&info).ok();
                        }
                    }
                    Update::Recovering => {
                        drop(probe_file.take());
                        let _ = updates.send(update);
                    }
                    Update::Priority(_) | Update::Youtube(_) => {
                        let _ = updates.send(update);
                    }
                    _ => {
                        ready = true;
                        let _ = updates.send(update);
                    }
                }
            }
            Ok(_) => thread::sleep(POLL),
            Err(_) => return Err("Сетевой помощник завершился неожиданно".into()),
        }
    }
}

fn publish_probe(info: &v2dpi_windows_network::ProbeTransport) -> io::Result<File> {
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    let path = crate::settings::directory()?.join("agent-session.json");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path)?;
    serde_json::to_writer(&mut file, info)?;
    file.flush()?;
    Ok(file)
}

pub fn worker(pid: u32) -> Result<(), String> {
    use windows_sys::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    if unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    } == 0
    {
        return Err(os_error());
    }
    let installed = machine::installed_worker().map_err(|e| e.to_string())?;
    let image = env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| e.to_string())?;
    if image != installed.canonicalize().map_err(|e| e.to_string())? {
        return Err("Запустите установленный сетевой компонент".into());
    }
    let directory = installed.parent().unwrap();
    let _environment = v2dpi_windows_network::prepare_worker_environment(directory)?;
    worker_for(pid, &installed)
}

fn worker_for(pid: u32, installed: &Path) -> Result<(), String> {
    let _parent = verify_parent(pid, installed)?;
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
        .open(pipe_name(pid))
        .map_err(|e| e.to_string())?;
    let mut server = 0;
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) == 0 || server != pid {
            return Err("Не удалось проверить приложение".into());
        }
    }
    let result = run_session(&mut pipe, installed.parent().unwrap());
    let _ = write_json(&mut pipe, &Update::Ended(result.clone()));
    result
}

fn write_json(pipe: &mut File, value: &impl Serialize) -> Result<(), String> {
    write_frame(pipe, &serde_json::to_vec(value).map_err(|e| e.to_string())?)
}

fn verify_parent(pid: u32, installed: &Path) -> Result<OwnedHandle, String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return Err(os_error());
        }
        let handle = OwnedHandle::from_raw_handle(handle);
        let mut image = vec![0; 32768];
        let mut len = image.len() as u32;
        if QueryFullProcessImageNameW(
            handle.as_raw_handle(),
            PROCESS_NAME_WIN32,
            image.as_mut_ptr(),
            &mut len,
        ) == 0
        {
            return Err(os_error());
        }
        let parent = OsString::from_wide(&image[..len as usize]);
        if Path::new(&parent) != installed {
            return Err("Сетевой помощник принимает команды только от V2DPI".into());
        }
        Ok(handle)
    }
}

fn run_session(pipe: &mut File, directory: &Path) -> Result<(), String> {
    serve(
        pipe,
        |r| {
            // A new session already resolves the post-resume interface. A wake
            // during startup is still observed by the next health check.
            service::take_resume();
            v2dpi_windows_network::try_start_with_wireguard(
                &r.uri,
                &r.profile,
                r.port,
                directory,
                r.wireguard.as_deref(),
            )
        },
        |s| {
            if service::take_resume() {
                Some(SessionError::Network("Windows вышла из сна".into()))
            } else {
                s.check()
            }
        },
        v2dpi_windows_network::Session::active_index,
        v2dpi_windows_network::Session::youtube_status,
        |s| Some(s.probe.clone()),
    )
}

fn serve<S>(
    pipe: &mut File,
    mut start: impl FnMut(&Request) -> Result<S, SessionError>,
    failure: impl Fn(&mut S) -> Option<SessionError>,
    active: impl Fn(&S) -> Option<usize>,
    caches: impl Fn(
        &S,
        Option<v2dpi_windows_network::YouTubeCommand>,
    ) -> v2dpi_windows_network::YouTubeSnapshot,
    probe: impl Fn(&S) -> Option<v2dpi_windows_network::ProbeTransport>,
) -> Result<(), String> {
    let mut request: Request =
        serde_json::from_slice(&read_frame(pipe)?).map_err(|e| e.to_string())?;
    request.validate()?;
    let mut session = start(&request).map_err(SessionError::message)?;
    let mut exclusions = v2dpi_windows_network::YouTubeSnapshot::default();
    let mut previous = None;
    let mut checked = None::<Instant>;
    let publish = |pipe: &mut File, session: &S| -> Result<(), String> {
        if let Some(info) = probe(session) {
            write_json(pipe, &Update::Probe(info))?;
        }
        Ok(())
    };
    publish(pipe, &session)?;
    write_json(pipe, &Update::Connected)?;
    loop {
        if service::stopping() {
            break;
        }
        if available(pipe)? >= 4 {
            let command = read_frame(pipe)?;
            if command == b"stop" {
                break;
            }
            let next = match serde_json::from_slice(&command).map_err(|e| e.to_string())? {
                Change::Profile(request) => request,
                Change::Youtube { command } => {
                    exclusions = caches(&session, Some(command));
                    write_json(pipe, &Update::Youtube(exclusions.clone()))?;
                    continue;
                }
            };
            if let Err(error) = next.validate() {
                publish(pipe, &session)?;
                write_json(pipe, &Update::Changed(Err(error)))?;
                continue;
            }
            drop(session);
            previous = None;
            checked = None;
            match start(&next) {
                Ok(new) => {
                    session = new;
                    request = next;
                    publish(pipe, &session)?;
                    write_json(pipe, &Update::Changed(Ok(())))?;
                }
                Err(error) => {
                    // The supervisor serializes changes. Only Stop can be queued
                    // while a change is in flight. Avoid reactivating on exit.
                    if available(pipe)? >= 4 {
                        if read_frame(pipe)? == b"stop" {
                            return Ok(());
                        }
                        return Err("Некорректная команда во время переключения".into());
                    }
                    let error = error.message();
                    match start(&request) {
                        Ok(restored) => {
                            session = restored;
                            publish(pipe, &session)?;
                            write_json(pipe, &Update::Changed(Err(error)))?;
                        }
                        Err(SessionError::Other(restore)) => {
                            return Err(format!("{error}. Восстановление: {restore}"));
                        }
                        Err(SessionError::Network(_)) => {
                            write_json(pipe, &Update::Changed(Err(error)))?;
                            let Some(restored) = recover(pipe, &request, &mut start)? else {
                                return Ok(());
                            };
                            session = restored;
                            publish(pipe, &session)?;
                            write_json(pipe, &Update::Connected)?;
                        }
                    }
                }
            }
        }
        if checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            checked = Some(Instant::now());
            let current = caches(&session, None);
            if exclusions != current {
                write_json(pipe, &Update::Youtube(current.clone()))?;
                exclusions = current;
            }
            if matches!(request.uri, ServerRoute::Priority(_)) {
                let next = active(&session);
                if Some(next) != previous {
                    write_json(pipe, &Update::Priority(next))?;
                    previous = Some(next);
                }
            }
        }
        match failure(&mut session) {
            Some(SessionError::Network(_)) => {
                drop(session);
                let Some(restored) = recover(pipe, &request, &mut start)? else {
                    return Ok(());
                };
                session = restored;
                previous = None;
                checked = None;
                publish(pipe, &session)?;
                write_json(pipe, &Update::Connected)?;
            }
            Some(SessionError::Other(error)) => return Err(error),
            None => (),
        }
        thread::sleep(POLL);
    }
    drop(session);
    Ok(())
}

// Keep the control pipe open after releasing the old tunnel. The GUI can
// cancel while Windows is restoring Wi-Fi, DHCP or DNS.
fn recover<S>(
    pipe: &mut File,
    request: &Request,
    start: &mut impl FnMut(&Request) -> Result<S, SessionError>,
) -> Result<Option<S>, String> {
    write_json(pipe, &Update::Recovering)?;
    let mut next_try = Instant::now() + Duration::from_secs(2);
    while !service::stopping() {
        if available(pipe)? >= 4 {
            let frame = read_frame(pipe)?;
            if frame == b"stop" {
                break;
            }
            // A profile switch can cross the Recovering notification in transit.
            if matches!(
                serde_json::from_slice::<Change>(&frame).map_err(|e| e.to_string())?,
                Change::Youtube { .. }
            ) {
                continue;
            }
            write_json(
                pipe,
                &Update::Changed(Err("Дождитесь восстановления сети".into())),
            )?;
            continue;
        }
        if Instant::now() >= next_try {
            match start(request) {
                Ok(session) => return Ok(Some(session)),
                Err(SessionError::Network(_)) => next_try = Instant::now() + Duration::from_secs(3),
                Err(SessionError::Other(error)) => return Err(error),
            }
        }
        thread::sleep(POLL);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for_client(pipe: &File) {
        let start = Instant::now();
        while !peer_connected(pipe).unwrap() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(POLL);
        }
        unsafe {
            assert_ne!(
                SetNamedPipeHandleState(pipe.as_raw_handle(), &PIPE_WAIT, null_mut(), null_mut()),
                0
            );
        }
    }

    #[test]
    fn failed_switch_restores_the_previous_configuration_in_the_same_worker() {
        let pipe_id = std::process::id() | (1 << 31);
        let mut pipe = create_pipe(pipe_id).unwrap();
        let client = thread::spawn(move || {
            let mut end = OpenOptions::new()
                .read(true)
                .write(true)
                .open(pipe_name(pipe_id))
                .unwrap();
            let mut starts = Vec::new();
            serve(
                &mut end,
                |r| {
                    starts.push(r.port);
                    if r.port == 52002 {
                        return Err(SessionError::Other("занято".into()));
                    }
                    Ok(())
                },
                |_| None,
                |_| None,
                |_, _| Default::default(),
                |_| None,
            )
            .unwrap();
            starts
        });
        wait_for_client(&pipe);
        let mut r = Request {
            wireguard: None,
            uri: ServerRoute::Single(
                "vless://00000000-0000-4000-8000-000000000001@vpn.example:443?security=tls".into(),
            ),
            profile: include_str!("../../network/src/legacy-default.json").into(),
            port: 52000,
        };
        let update =
            |p: &mut File| serde_json::from_slice::<Update>(&read_frame(p).unwrap()).unwrap();
        write_json(&mut pipe, &r).unwrap();
        assert!(matches!(update(&mut pipe), Update::Connected));
        r.port = 52001;
        write_json(&mut pipe, &r).unwrap();
        assert!(matches!(update(&mut pipe), Update::Changed(Ok(()))));
        r.port = 52002;
        write_json(&mut pipe, &r).unwrap();
        assert!(matches!(update(&mut pipe), Update::Changed(Err(e)) if e == "занято"));
        write_frame(&mut pipe, b"stop").unwrap();
        assert_eq!(client.join().unwrap(), [52000, 52001, 52002, 52001]);
    }

    fn check_recovery(cancel: bool) {
        let pipe_id = std::process::id() | if cancel { 1 << 29 } else { 1 << 30 };
        let mut pipe = create_pipe(pipe_id).unwrap();
        let client = thread::spawn(move || {
            let mut end = OpenOptions::new()
                .read(true)
                .write(true)
                .open(pipe_name(pipe_id))
                .unwrap();
            let mut attempts = 0;
            serve(
                &mut end,
                |r| {
                    assert_eq!(r.port, 52000);
                    assert!(matches!(r.uri, ServerRoute::WithoutServer));
                    attempts += 1;
                    match attempts {
                        2 => Err(SessionError::Network("Маршрут временно недоступен".into())),
                        n => Ok(n),
                    }
                },
                |attempt| (*attempt == 1).then(|| SessionError::Network("Потерян Wi-Fi".into())),
                |_| None,
                |_, _| Default::default(),
                |_| None,
            )
            .unwrap();
            attempts
        });
        wait_for_client(&pipe);
        let mut r = Request {
            wireguard: None,
            uri: ServerRoute::WithoutServer,
            profile: include_str!("../../network/src/legacy-default.json").into(),
            port: 52000,
        };
        write_json(&mut pipe, &r).unwrap();
        let update =
            |p: &mut File| serde_json::from_slice::<Update>(&read_frame(p).unwrap()).unwrap();
        assert!(matches!(update(&mut pipe), Update::Connected));
        assert!(matches!(update(&mut pipe), Update::Recovering));
        if !cancel {
            // A late switch must not replace the last acknowledged configuration.
            r.port = 52001;
            write_json(&mut pipe, &r).unwrap();
            assert!(matches!(update(&mut pipe), Update::Changed(Err(_))));
            assert!(matches!(update(&mut pipe), Update::Connected));
        }
        write_frame(&mut pipe, b"stop").unwrap();
        assert_eq!(client.join().unwrap(), if cancel { 1 } else { 3 });
    }

    #[test]
    fn lost_network_reconnects_with_the_committed_request_when_the_route_returns() {
        check_recovery(false);
    }

    #[test]
    fn disconnect_while_offline_cancels_the_reconnect() {
        check_recovery(true);
    }

    #[test]
    fn foreign_process_cannot_request_a_service_session() {
        let path = env::current_exe()
            .unwrap()
            .with_file_name("different-client.exe");
        assert!(verify_parent(std::process::id(), &path).is_err());
    }

    #[test]
    fn local_worker_rejects_invalid_request_before_network_start() {
        let pid = std::process::id();
        let mut pipe = create_pipe(pid).unwrap();
        assert!(!peer_connected(&pipe).unwrap());
        let client = thread::spawn(move || worker_for(pid, &env::current_exe().unwrap()));
        wait_for_client(&pipe);
        let bad_request = Request {
            wireguard: None,
            uri: ServerRoute::Single(String::new()),
            profile: " ".repeat(280_000),
            port: 0,
        };
        write_frame(&mut pipe, &serde_json::to_vec(&bad_request).unwrap()).unwrap();
        let reply: Update = serde_json::from_slice(&read_frame(&mut pipe).unwrap()).unwrap();
        assert!(
            matches!(reply, Update::Ended(Err(message)) if message == "Порт должен быть от 1024 до 65535")
        );
        assert!(client.join().unwrap().is_err());
    }
}
