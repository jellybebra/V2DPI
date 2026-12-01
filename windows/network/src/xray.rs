use crate::{
    session::{launch, Engine},
    uplink::Endpoint,
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener},
    path::Path,
    thread,
    time::Duration,
};
use tokio::{
    net::{TcpSocket, TcpStream},
    sync::oneshot,
    time::timeout,
};

pub(super) struct Client {
    pub port: u16,
    engine: Engine,
    priority: Option<Engine>,
    relay: Option<FastConnect>,
}

impl Client {
    pub fn start(server: Value, endpoint: &Endpoint, fast: bool, network: &Path) -> Result<Self> {
        let remote_port = server["settings"]["port"]
            .as_u64()
            .context("Нет порта VLESS")? as u16;
        let dest = SocketAddrV4::new(endpoint.remote, remote_port);
        let relay = if fast {
            Some(FastConnect::start(
                endpoint.interface,
                endpoint.source,
                dest,
            )?)
        } else {
            None
        };
        let xray_dest = relay
            .as_ref()
            .map_or(dest, |r| SocketAddrV4::new(Ipv4Addr::LOCALHOST, r.port));
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let config = config(
            server,
            xray_dest,
            port,
            (!fast && !endpoint.remote.is_loopback()).then_some(endpoint.alias.as_str()),
        );
        let engine = launch(
            network,
            network,
            "xray.exe",
            &["run".into(), "-c".into(), "stdin:".into()],
            Some(&serde_json::to_vec(&config)?),
            " started",
        )?;
        Ok(Self {
            port,
            engine,
            priority: None,
            relay,
        })
    }
    pub fn pool(
        route: &v2dpi_profile::priority::Route,
        endpoint: &Endpoint,
        fast: bool,
        network: &Path,
    ) -> Result<Self> {
        let pool = v2dpi_profile::priority::PoolConfig::new(route, fast)?;
        let engine = launch(
            network,
            network,
            "xray.exe",
            &["run".into(), "-c".into(), "stdin:".into()],
            Some(&serde_json::to_vec(&pool.xray)?),
            " started",
        )?;
        let priority = launch(
            network,
            network,
            "cudy-dns.exe",
            &[
                "-priority".into(),
                "-interface".into(),
                endpoint.alias.clone(),
            ],
            Some(&serde_json::to_vec(&pool.gateway)?),
            "V2DPI priority ready",
        )?;
        Ok(Self {
            port: pool.port,
            engine,
            priority: Some(priority),
            relay: None,
        })
    }
    pub fn active_index(&self) -> Option<usize> {
        self.priority
            .as_ref()
            .and_then(|_| v2dpi_profile::priority::active_index(self.port))
    }
    pub fn failure(&mut self) -> Option<String> {
        self.engine
            .failure()
            .or_else(|| self.priority.as_mut().and_then(Engine::failure))
            .or_else(|| {
                self.relay.as_ref().and_then(|r| {
                    r.thread
                        .as_ref()
                        .is_some_and(|t| t.is_finished())
                        .then(|| "Помощник быстрого подключения завершился".into())
                })
            })
    }
}

fn config(mut outbound: Value, dest: SocketAddrV4, port: u16, iface: Option<&str>) -> Value {
    outbound["settings"]["address"] = json!(dest.ip());
    outbound["settings"]["port"] = json!(dest.port());
    if let Some(name) = iface {
        outbound["streamSettings"]["sockopt"] = json!({"interface":name});
    }
    json!({"log":{"loglevel":"warning"},
        "inbounds":[{"listen":"127.0.0.1","port":port,"protocol":"socks","settings":{"udp":true}}],
        "outbounds":[outbound]})
}

// Windows exposes the initial SYN timeout via WSAIoctl, which Xray's
// customSockopt cannot invoke. This single-destination relay applies the
// timeout only to connect(), before Xray's unchanged TLS/REALITY bytes flow.
struct FastConnect {
    port: u16,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl FastConnect {
    fn start(index: u32, source: Ipv4Addr, remote: SocketAddrV4) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let listener = {
            let _enter = runtime.enter();
            tokio::net::TcpListener::from_std(listener)?
        };
        let (stop, mut done) = oneshot::channel();
        let thread=thread::Builder::new().name("V2DPI VLESS TCP".into()).spawn(move||runtime.block_on(async move{
            loop{
                let incoming=tokio::select!{ _=&mut done => break, accepted=listener.accept()=>accepted };
                let Ok((mut client,_))=incoming else{break;};
                tokio::spawn(async move{
                    if let Ok(mut upstream)=dial_twice(index,source,remote).await {
                        let _=tokio::io::copy_bidirectional(&mut client,&mut upstream).await;
                    }
                });
            }
        }))?;
        Ok(Self {
            port,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}
async fn dial_twice(index: u32, source: Ipv4Addr, remote: SocketAddrV4) -> io::Result<TcpStream> {
    for _ in 0..2 {
        let socket = TcpSocket::new_v4()?;
        zapret_core::bind_windows_interface(&socket2::SockRef::from(&socket), index)?;
        socket.bind(SocketAddr::V4(SocketAddrV4::new(source, 0)))?;
        match timeout(
            Duration::from_secs(2),
            socket.connect(SocketAddr::V4(remote)),
        )
        .await
        {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) if error.kind() != io::ErrorKind::TimedOut => return Err(error),
            _ => continue,
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}
impl Drop for FastConnect {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
