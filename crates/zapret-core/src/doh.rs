//! Keep at most one idle HTTPS socket per resolver and broker session.
//! Taking the socket out of the slot lets simultaneous lookups run independently.
use super::{http_body, Lease};
use anyhow::Result;
use std::{
    future::Future,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

pub(super) const IDLE_LIMIT: Duration = Duration::from_secs(30);

pub(super) struct Client<S> {
    idle: Mutex<Option<(Instant, S, Lease)>>,
}

impl<S> Default for Client<S> {
    fn default() -> Self {
        Self {
            idle: Mutex::new(None),
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    pub(super) fn expire(&self, now: Instant) {
        self.idle
            .lock()
            .unwrap()
            .take_if(|(at, _, _)| now.duration_since(*at) >= IDLE_LIMIT);
    }

    pub(super) async fn query(
        &self,
        request: &[u8],
        connect: impl Future<Output = Result<(S, Lease)>>,
    ) -> Result<Vec<u8>> {
        let cached = self.idle.lock().unwrap().take();
        if let Some((_, stream, lease)) = cached.filter(|(at, _, _)| at.elapsed() < IDLE_LIMIT) {
            // A sleeping laptop or peer can leave a half-closed socket. Retry
            // this GET once on a fresh socket, inside the original DNS deadline.
            match timeout(Duration::from_secs(1), self.send(stream, lease, request)).await {
                Ok(Err(err)) if err.is::<std::io::Error>() => {}
                Err(_) => {}
                Ok(result) => return result,
            }
        }
        let (stream, lease) = connect.await?;
        self.send(stream, lease, request).await
    }

    async fn send(&self, mut stream: S, lease: Lease, request: &[u8]) -> Result<Vec<u8>> {
        stream.write_all(request).await?;
        stream.flush().await?;
        let (body, keep) = http_body(&mut stream).await?;
        if keep {
            *self.idle.lock().unwrap() = Some((Instant::now(), stream, lease));
        }
        Ok(body)
    }
}
