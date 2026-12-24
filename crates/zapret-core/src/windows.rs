use super::*;
use std::{os::windows::io::AsRawSocket, thread};
use windows_sys::Win32::Networking::WinSock::{
    setsockopt, WSAGetLastError, IPPROTO_IP, IP_UNICAST_IF,
};

pub fn bind_interface(socket: &Socket, index: u32) -> std::io::Result<()> {
    // Winsock expects the IPv4 interface index in network byte order.
    let index = index.to_be_bytes();
    let result = unsafe {
        setsockopt(
            socket.as_raw_socket() as _,
            IPPROTO_IP,
            IP_UNICAST_IF,
            index.as_ptr(),
            index.len() as i32,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(unsafe {
            WSAGetLastError()
        }))
    }
}

pub struct WindowsBroker {
    pub port: u16,
    pub youtube_retries: YouTubeRetries,
    stop: watch::Sender<bool>,
    thread: Option<thread::JoinHandle<Result<()>>>,
}

impl WindowsBroker {
    pub fn failure(&mut self) -> Option<String> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        let reason = match self.thread.take()?.join() {
            Ok(Err(e)) => e.to_string(),
            _ => "Локальный SOCKS-помощник завершился".into(),
        };
        Some(reason)
    }
}
impl Drop for WindowsBroker {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn spawn_windows_broker(
    interface_index: u32,
    source_ip: Ipv4Addr,
    youtube_startup_retry: bool,
    port: u16,
) -> Result<WindowsBroker> {
    anyhow::ensure!(
        port >= 1024 && !(41000..=42023).contains(&port),
        "Недопустимый локальный порт"
    );
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .with_context(|| format!("Локальный порт {port} недоступен"))?;
    listener.set_nonblocking(true)?;
    let pool = Pool::new(
        Config {
            youtube_startup_retry,
            interface: interface_index.to_string(),
            source_ip,
            listen_port: port,
            port_start: 41000,
            port_end: 42023,
        },
        false,
        Default::default(),
    )?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    // Register the pre-bound socket before signalling readiness to sing-box.
    let listener = {
        let _guard = runtime.enter();
        TcpListener::from_std(listener)?
    };
    let youtube_retries = pool.youtube_retries.clone();
    let (stop, shutdown) = watch::channel(false);
    let thread = thread::Builder::new()
        .name("V2DPI SOCKS".into())
        .spawn(move || {
            let result = runtime.block_on(serve_listener(pool, shutdown, listener));
            // A cancelled OS DNS lookup may still be finishing in Tokio's
            // blocking pool. Disconnect must release the TUN promptly.
            runtime.shutdown_timeout(Duration::from_secs(1));
            result
        })?;
    Ok(WindowsBroker {
        port,
        youtube_retries,
        stop,
        thread: Some(thread),
    })
}
