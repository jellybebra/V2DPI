//! One authenticated, fixed-destination HTTPS request per temporary strategy.
//! The network worker owns this listener. Its normal broker, DNS and TUN do not participate.
use crate::{bind_interface, public_ipv4};
use anyhow::{bail, ensure, Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::{client::conn::http1, Request};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::watch,
    time::timeout,
};
use tokio_rustls::{rustls, TlsConnector};
use url::Url;
use v2dpi_profile::probe::{TrialEndpoint, TrialRequest, MAX_TRIAL_BYTES};

pub trait Engine: Send {
    fn check(&mut self) -> Result<()>;
    fn matched_sections(&self) -> Result<Vec<usize>>;
}

/// The pinned engines log positive user section numbers and a default empty
/// section numbered zero. Keep only the indices, never return packet contents.
pub fn read_matches(path: &std::path::Path) -> Result<Vec<usize>> {
    use std::{
        collections::BTreeSet,
        io::{BufRead, BufReader, Read},
    };
    let file = std::fs::File::open(path)?;
    let mut ids = BTreeSet::new();
    for line in BufReader::new(file.take(1024 * 1024)).split(b'\n') {
        let line = line?;
        let text = String::from_utf8_lossy(&line);
        let id = text
            .trim()
            .strip_prefix("desync profile ")
            .and_then(|s| s.strip_suffix(" matches"))
            .and_then(|n| n.parse::<usize>().ok());
        if let Some(id) = id.filter(|n| *n > 0) {
            ids.insert(id);
        }
    }
    Ok(ids.into_iter().collect())
}

pub struct Path {
    pub interface_index: u32,
    pub engine: Option<Box<dyn Engine>>,
}

pub struct Service {
    pub endpoint: TrialEndpoint,
    stop: watch::Sender<bool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

type Setup = dyn Fn(Option<&Value>, SocketAddrV4, SocketAddrV4) -> Result<Path> + Send + Sync;

impl Service {
    pub fn start(
        source: Ipv4Addr,
        setup: impl Fn(Option<&Value>, SocketAddrV4, SocketAddrV4) -> Result<Path>
            + Send
            + Sync
            + 'static,
    ) -> Result<Self> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(|e| anyhow::anyhow!("{e}"))?;
        let port = listener.local_addr()?.port();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let tls = connector(roots)?;
        let (stop, mut shutdown) = watch::channel(false);
        let worker = thread::Builder::new()
            .name("V2DPI HTTPS trial".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let Ok(listener) = TcpListener::from_std(listener) else {
                        return;
                    };
                    let serve = async {
                        while let Ok((mut stream, _)) = listener.accept().await {
                            // Each candidate has sole ownership of its socket and engine.
                            let _ = timeout(
                                Duration::from_secs(40),
                                handle(&mut stream, &token, source, &setup, &tls),
                            )
                            .await;
                        }
                    };
                    tokio::select! { biased; _ = shutdown.changed() => {}, _ = serve => {} }
                });
            })?;
        Ok(Self {
            endpoint: TrialEndpoint {
                port,
                token,
                supports_tls_timeout: true,
            },
            stop,
            worker: Some(worker),
        })
    }
}

fn connector(roots: rustls::RootCertStore) -> Result<TlsConnector> {
    let mut conf = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    // A previous successful variant must not change the ClientHello of the next.
    conf.resumption = rustls::client::Resumption::disabled();
    Ok(TlsConnector::from(Arc::new(conf)))
}

async fn handle(
    stream: &mut TcpStream,
    token: &[u8; 32],
    source: Ipv4Addr,
    setup: &Setup,
    tls: &TlsConnector,
) -> Result<()> {
    let mut supplied = [0; 32];
    timeout(Duration::from_secs(2), stream.read_exact(&mut supplied)).await??;
    ensure!(supplied == *token, "Unauthorized");
    let payload = timeout(Duration::from_secs(4), async {
        let n = stream.read_u32().await? as usize;
        ensure!(n <= MAX_TRIAL_BYTES, "Профиль слишком большой");
        let mut payload = vec![0; n];
        stream.read_exact(&mut payload).await?;
        anyhow::Ok(payload)
    })
    .await??;
    let began = Instant::now();
    let mut eof = [0; 1];
    let execute = async {
        let req: TrialRequest = serde_json::from_slice(&payload)?;
        public_ipv4(req.ip, false)?;
        run(&req, source, setup, tls).await
    };
    let answer = tokio::select! {
        biased;
        _ = stream.read(&mut eof) => return Ok(()),
        result = execute => result,
    };
    let mut reply = answer.unwrap_or_else(|e| json!({"opened":false, "error":format!("{e:#}")}));
    reply["elapsed_ms"] = json!(began.elapsed().as_millis());
    stream.write_all(&serde_json::to_vec(&reply)?).await?;
    stream.shutdown().await?;
    Ok(())
}

fn reserve(source: Ipv4Addr) -> Result<(Socket, SocketAddrV4)> {
    // Bind before installing the capture filter and retain the descriptor until
    // after the engine exits. Do not borrow the production broker's port range.
    for _ in 0..16 {
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            use windows_sys::Win32::Networking::WinSock::{
                setsockopt, WSAGetLastError, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
            };
            let on = 1i32;
            let rc = unsafe {
                setsockopt(
                    socket.as_raw_socket() as _,
                    SOL_SOCKET,
                    SO_EXCLUSIVEADDRUSE,
                    (&on as *const i32).cast(),
                    std::mem::size_of_val(&on) as i32,
                )
            };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(unsafe { WSAGetLastError() }).into());
            }
        }
        socket.bind(&SocketAddrV4::new(source, 0).into())?;
        let addr = socket
            .local_addr()?
            .as_socket_ipv4()
            .context("Нет адреса сокета")?;
        if !(41000..=42023).contains(&addr.port()) {
            return Ok((socket, addr));
        }
    }
    bail!("Нет свободного порта для пробы")
}

async fn run(
    req: &TrialRequest,
    source: Ipv4Addr,
    setup: &Setup,
    tls: &TlsConnector,
) -> Result<Value> {
    let url = Url::parse(&req.url)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && req.url.len() <= 8192,
        "Нужен HTTPS URL без учётных данных и фрагмента"
    );
    let host = url.host_str().context("Нет имени сайта")?;
    ensure!(
        !host.contains(':') && host.parse::<Ipv4Addr>().map_or(true, |ip| ip == req.ip),
        "Адрес в URL и адрес пробы различаются"
    );
    ensure!(
        req.expect
            .as_ref()
            .is_none_or(|s| !s.is_empty() && s.len() <= 1024),
        "Искомый текст должен занимать от 1 до 1024 байт"
    );
    if let Some(p) = &req.profile {
        v2dpi_profile::validation::parse(&p.to_string())?;
    }
    let dest = SocketAddrV4::new(
        req.ip,
        url.port_or_known_default().context("Нет порта сайта")?,
    );
    let (reserved, local) = reserve(source)?;
    let mut path = setup(req.profile.as_ref(), local, dest)?;
    ensure!(path.interface_index != 0, "Нет интерфейса для проверки");
    bind_interface(&reserved, path.interface_index)
        .context("Не удалось привязать тестовый сокет к интерфейсу")?;
    reserved.set_nonblocking(true)?;
    let socket = TcpSocket::from_std_stream(reserved.try_clone()?.into());
    let phase = std::cell::Cell::new("tcp");
    let http_status = std::cell::Cell::new(None::<u16>);
    let request = async {
        let stream = socket.connect(dest.into()).await.context("TCP")?;
        let name = rustls::pki_types::ServerName::try_from(host.to_owned())?;
        phase.set("tls");
        let handshake = tls.connect(name, stream);
        let tls = match req.tls_timeout_secs {
            Some(seconds) => timeout(Duration::from_secs(seconds.into()), handshake)
                .await
                .context("Истекло время ожидания TLS")?,
            None => handshake.await,
        }
        .context("TLS")?;
        phase.set("http");
        let (mut client, conn) = http1::Builder::new()
            .max_buf_size(32 * 1024)
            .handshake(TokioIo::new(tls))
            .await?;
        let fetch = async {
            let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
            let message = Request::get(&url[url::Position::BeforePath..url::Position::AfterQuery])
                .header("Host", authority)
                .header("User-Agent", "V2DPI")
                .header("Accept-Encoding", "identity")
                .header("Connection", "close")
                .body(Empty::<Bytes>::new())?;
            let response = client.send_request(message).await.context("HTTP")?;
            let status = response.status();
            http_status.set(Some(status.as_u16()));
            phase.set("body");
            let mut body = response.into_body();
            let mut sample = Vec::new();
            const MAX: usize = 256 * 1024;
            while sample.len() < MAX {
                let Some(frame) = body.frame().await else {
                    break;
                };
                if let Ok(data) = frame?.into_data() {
                    let available = MAX - sample.len();
                    sample.extend_from_slice(&data[..data.len().min(available)]);
                }
            }
            let matched = req
                .expect
                .as_ref()
                .map(|s| sample.windows(s.len()).any(|part| part == s.as_bytes()));
            anyhow::Ok(
                json!({"opened":status.is_success() && matched!=Some(false),"http_status":status.as_u16(),
                "body_bytes_checked":sample.len(),"text_matched":matched}),
            )
        };
        // Poll the driver alongside the request without leaving a detached task
        // or socket alive if the controller cancels in the middle of TLS/HTTP.
        tokio::pin!(fetch);
        tokio::select! { biased; result = &mut fetch => result,
        ended = conn => { ended.context("HTTP transport")?; fetch.await } }
    };
    let mut result = match timeout(Duration::from_secs(14), request).await {
        Ok(Ok(response)) => response,
        Ok(Err(e)) => {
            json!({"opened":false, "phase":phase.get(), "http_status":http_status.get(), "error":format!("{e:#}")})
        }
        Err(_) => {
            json!({"opened":false, "phase":phase.get(), "http_status":http_status.get(), "error":"Сайт не ответил за 14 секунд"})
        }
    };
    if let Some(engine) = &mut path.engine {
        engine.check()?;
        result["matched_sections"] = json!(engine.matched_sections()?);
    } else if req.profile.is_some() {
        result["matched_sections"] = json!([]);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn only_authorized_public_requests_reach_the_engine_factory() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let service = Service::start(Ipv4Addr::LOCALHOST, move |_, local, _| {
            assert!(!(41000..=42023).contains(&local.port()));
            counter.fetch_add(1, Ordering::SeqCst);
            bail!("end of fixture")
        })
        .unwrap();
        let mut req = TrialRequest {
            url: "https://example.com/".into(),
            ip: Ipv4Addr::LOCALHOST,
            expect: None,
            profile: None,
            tls_timeout_secs: None,
        };
        assert!(service.endpoint.supports_tls_timeout);
        let mut legacy = serde_json::to_value(&service.endpoint).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("supports_tls_timeout");
        let legacy: TrialEndpoint = serde_json::from_value(legacy).unwrap();
        assert!(!legacy.supports_tls_timeout);
        assert!(serde_json::to_value(&req)
            .unwrap()
            .get("tls_timeout_secs")
            .is_none());
        let mut wrong = service.endpoint.clone();
        wrong.token[0] ^= 1;
        assert!(wrong.measure(&req).is_err());
        assert_eq!(service.endpoint.measure(&req).unwrap()["opened"], false);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // The factory stops before any remote connection.
        req.ip = Ipv4Addr::new(1, 1, 1, 1);
        assert_eq!(
            service.endpoint.measure(&req).unwrap()["error"],
            "end of fixture"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
