//! Shorten the player's first silent request to a regional YouTube cache.
//! The browser owns the fallback URL. Never replay a request or terminate TLS.
use super::Host;
use socket2::SockRef;
use std::{
    collections::BTreeMap,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    time::{Instant, Sleep},
};
use tokio_rustls::rustls::server::Acceptor;

const STARTUP: Duration = Duration::from_secs(8);
const SILENCE: Duration = Duration::from_millis(1200);
const STREAMING: usize = 16 * 1024;

fn regional(name: &str) -> bool {
    let Some((rr, group)) = name.split_once("---sn-") else {
        return false;
    };
    rr.strip_prefix("rr")
        .is_some_and(|n| !n.is_empty() && n.len() <= 2 && n.bytes().all(|c| c.is_ascii_digit()))
        && matches!(
            group,
            "gvnuxaxjvh-3gg6.googlevideo.com"
                | "gvnuxaxjvh-3ggl.googlevideo.com"
                | "gvnuxaxjvh-3ggz.googlevideo.com"
                | "hxb54vo-3gg6.googlevideo.com"
        )
}

pub(super) fn candidate(host: &Host) -> bool {
    match host {
        Host::Domain(name) => regional(name) || name.parse::<std::net::Ipv4Addr>().is_ok(),
        Host::Ip(_) => true,
    }
}

const MAX_CACHES: usize = 32;
const SKIPS: u8 = 3;
const FAILURE_WINDOW: Duration = Duration::from_secs(120);
const EXCLUSION_TTL: Duration = Duration::from_secs(60);

const MAX_EVENTS: usize = 64;

struct Cache {
    since: Instant,
    recorded_at: u64,
    remaining: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum Decision {
    Retry,
    Exclude,
    Expire,
    Skip,
    Restore,
    Reset,
    Traffic,
    Evict,
    Forget,
    StatsReset,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Event {
    at: u64,
    host: String,
    kind: Decision,
    remaining: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct YouTubeSnapshot {
    pub network: Option<String>,
    session: u64,
    stats: BTreeMap<String, Measurements>,
    pub exclusions: BTreeMap<String, u8>,
    pub recorded: BTreeMap<String, u64>,
    events: std::collections::VecDeque<Event>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Measurements {
    starts: u32,
    millis: u64,
    retries: u32,
    exclusions: u32,
    skips: u32,
}

#[derive(Default)]
struct Sample {
    values: Measurements,
    last: Option<Instant>,
}

#[derive(Default)]
struct State {
    session: Option<u64>,
    stats: BTreeMap<String, Sample>,
    caches: BTreeMap<String, Cache>,
    events: std::collections::VecDeque<Event>,
}

fn timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl State {
    // Check both clocks: on some platforms the monotonic clock pauses during sleep.
    // Consuming a skip never extends the original deadline.
    fn expire(&mut self, now: Instant, wall: u64) {
        let mut expired = Vec::new();
        self.caches.retain(|name, cache| {
            let ttl = if cache.remaining == 0 {
                FAILURE_WINDOW
            } else {
                EXCLUSION_TTL
            };
            let stale = now.saturating_duration_since(cache.since) >= ttl
                || wall.saturating_sub(cache.recorded_at) >= ttl.as_millis() as u64;
            if stale {
                expired.push((name.clone(), cache.remaining));
            }
            !stale
        });
        for (host, remaining) in expired {
            self.record(&host, Decision::Expire, remaining);
        }
    }

    fn sample(&mut self, name: &str, now: Instant) -> &mut Sample {
        if self.stats.len() >= MAX_CACHES && !self.stats.contains_key(name) {
            if let Some(oldest) = self
                .stats
                .iter()
                .min_by_key(|(_, s)| s.last)
                .map(|(h, _)| h.clone())
            {
                self.stats.remove(&oldest);
                self.record(&oldest, Decision::Forget, 0);
            }
        }
        let sample = self.stats.entry(name.into()).or_default();
        sample.last = Some(now);
        sample
    }

    fn record(&mut self, name: &str, kind: Decision, remaining: u8) {
        if self.events.len() == MAX_EVENTS {
            self.events.pop_back();
        }
        self.events.push_front(Event {
            at: timestamp(),
            host: name.into(),
            kind,
            remaining,
        });
    }
}

/// A cache name is always data, never a request to delete statistics.
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum YouTubeCommand {
    Restore { host: String },
    ClearHistory,
    ClearStatistics,
}

/// A broker owns one network session. Keep no browsing history on disk.
#[derive(Clone, Default)]
pub struct YouTubeRetries(Arc<Mutex<State>>);

impl YouTubeRetries {
    fn allow(&self, name: &str, now: Instant) -> bool {
        let mut state = self.0.lock().unwrap();
        let at = timestamp();
        state.expire(now, at);
        if let Some(cache) = state.caches.get_mut(name) {
            if now.saturating_duration_since(cache.since) < STARTUP || cache.remaining > 0 {
                return false;
            }
            cache.remaining = SKIPS;
            cache.since = now;
            cache.recorded_at = at;
            state.record(name, Decision::Exclude, SKIPS);
            let counts = &mut state.sample(name, now).values;
            counts.exclusions = counts.exclusions.saturating_add(1);
        } else {
            if state.caches.len() >= MAX_CACHES {
                if let Some(oldest) = state
                    .caches
                    .iter()
                    .min_by_key(|(_, c)| (c.remaining > 0, c.since))
                    .map(|(n, _)| n.clone())
                {
                    state.caches.remove(&oldest);
                    state.record(&oldest, Decision::Evict, 0);
                }
            }
            state.caches.insert(
                name.into(),
                Cache {
                    since: now,
                    recorded_at: at,
                    remaining: 0,
                },
            );
            state.record(name, Decision::Retry, 0);
        }
        let counts = &mut state.sample(name, now).values;
        counts.retries = counts.retries.saturating_add(1);
        true
    }

    pub(super) fn skip(&self, name: &str) -> bool {
        self.skip_at(name, Instant::now())
    }

    fn skip_at(&self, name: &str, now: Instant) -> bool {
        let mut state = self.0.lock().unwrap();
        state.expire(now, timestamp());
        let Some(cache) = state.caches.get_mut(name).filter(|c| c.remaining > 0) else {
            return false;
        };
        cache.remaining -= 1;
        let remaining = cache.remaining;
        if remaining == 0 {
            state.caches.remove(name);
        }
        let counts = &mut state.sample(name, now).values;
        counts.skips = counts.skips.saturating_add(1);
        state.record(name, Decision::Skip, remaining);
        true
    }

    fn traffic(&self, name: &str, elapsed: Duration) {
        let mut state = self.0.lock().unwrap();
        let at = timestamp();
        let now = Instant::now();
        state.expire(now, at);
        let sample = state.sample(name, now);
        sample.values.starts = sample.values.starts.saturating_add(1);
        sample.values.millis = sample
            .values
            .millis
            .saturating_add(elapsed.as_millis() as u64);
        // Show the first recovery after a retry, but group parallel successes.
        if state.caches.remove(name).is_some()
            || !state
                .events
                .iter()
                .find(|e| e.host == name)
                .is_some_and(|e| e.kind == Decision::Traffic && at.saturating_sub(e.at) < 30000)
        {
            state.record(name, Decision::Traffic, 0);
        }
    }

    pub fn apply(&self, command: YouTubeCommand) {
        match command {
            YouTubeCommand::Restore { host } => self.restore(&host),
            YouTubeCommand::ClearHistory => self.clear_history(),
            YouTubeCommand::ClearStatistics => self.clear_statistics(),
        }
    }

    pub fn restore(&self, name: &str) {
        let mut state = self.0.lock().unwrap();
        state.expire(Instant::now(), timestamp());
        if let Some(c) = state.caches.remove(name) {
            state.record(
                name,
                if c.remaining > 0 {
                    Decision::Restore
                } else {
                    Decision::Reset
                },
                0,
            );
        }
    }

    pub fn clear_statistics(&self) {
        let mut state = self.0.lock().unwrap();
        if !state.stats.is_empty() {
            state.stats.clear();
            state.record("", Decision::StatsReset, 0);
        }
    }

    pub fn clear_history(&self) {
        self.0.lock().unwrap().events.clear();
    }

    pub fn snapshot(&self) -> YouTubeSnapshot {
        let mut state = self.0.lock().unwrap();
        state.expire(Instant::now(), timestamp());
        let mut result = YouTubeSnapshot {
            network: None,
            session: *state.session.get_or_insert_with(timestamp),
            stats: state
                .stats
                .iter()
                .map(|(h, s)| (h.clone(), s.values.clone()))
                .collect(),
            events: state.events.clone(),
            ..Default::default()
        };
        for (host, c) in &state.caches {
            if c.remaining > 0 {
                result.exclusions.insert(host.clone(), c.remaining);
            }
            result.recorded.insert(host.clone(), c.recorded_at);
        }
        result
    }

    pub fn exclusions(&self) -> BTreeMap<String, u8> {
        self.snapshot().exclusions
    }
}

// Inspect record lengths across partial TCP writes. No payload is retained.
#[derive(Default)]
struct Records {
    header: [u8; 5],
    used: usize,
    remaining: usize,
}
impl Records {
    fn written(&mut self, mut data: &[u8]) -> bool {
        let mut request = false;
        while !data.is_empty() {
            if self.used < 5 {
                let n = (5 - self.used).min(data.len());
                self.header[self.used..self.used + n].copy_from_slice(&data[..n]);
                self.used += n;
                data = &data[n..];
                if self.used < 5 {
                    break;
                }
                self.remaining = u16::from_be_bytes([self.header[3], self.header[4]]) as usize;
            }
            let n = self.remaining.min(data.len());
            data = &data[n..];
            self.remaining -= n;
            if self.remaining == 0 {
                request |= self.header[0] == 23
                    && self.header[1] == 3
                    && u16::from_be_bytes([self.header[3], self.header[4]]) >= 300;
                self.used = 0;
            }
        }
        request
    }
}

struct Startup<'a> {
    remote: &'a mut TcpStream,
    retries: &'a YouTubeRetries,
    until: Instant,
    name: Option<String>,
    hello: Option<Acceptor>,
    inspected: usize,
    records: Records,
    heard_server: bool,
    response_bytes: Option<usize>,
    alarm: Option<Pin<Box<Sleep>>>,
    aborted: bool,
}

impl Startup<'_> {
    fn done(&mut self) {
        self.name = None;
        self.hello = None;
        self.alarm = None;
    }
    fn written(&mut self, data: &[u8], cx: &Context<'_>) {
        if self.name.is_none() && self.hello.is_none() {
            return;
        }
        if Instant::now() >= self.until {
            self.done();
            return;
        }
        if let Some(parser) = self.hello.as_mut() {
            self.inspected += data.len();
            if self.inspected > 65536 {
                self.done();
                return;
            }
            let mut input = data;
            while !input.is_empty() {
                if !matches!(parser.read_tls(&mut input),Ok(n) if n>0) {
                    self.done();
                    return;
                }
                match parser.accept() {
                    Ok(Some(hello)) => {
                        self.name = hello
                            .client_hello()
                            .server_name()
                            .filter(|s| regional(s))
                            .map(str::to_owned);
                        self.hello = None;
                        if self.name.as_deref().is_some_and(|n| self.retries.skip(n)) {
                            self.aborted = true;
                            self.done();
                            return;
                        }
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        self.done();
                        return;
                    }
                }
            }
        }
        let request = self.records.written(data);
        if request && self.name.is_some() && self.heard_server && self.alarm.is_none() {
            let deadline = Instant::now() + SILENCE;
            if deadline >= self.until {
                self.done();
                return;
            }
            self.response_bytes.get_or_insert(0);
            self.alarm = Some(Box::pin(tokio::time::sleep_until(deadline)));
            cx.waker().wake_by_ref();
        }
    }
}

impl AsyncRead for Startup<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut *self.remote).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = result {
            self.heard_server = true;
            self.alarm = None;
            if let Some(bytes) = self.response_bytes.as_mut() {
                *bytes = bytes.saturating_add(buf.filled().len() - before);
                if *bytes >= STREAMING {
                    if let Some(name) = &self.name {
                        self.retries.traffic(
                            name,
                            Instant::now().saturating_duration_since(self.until - STARTUP),
                        );
                    }
                    self.done();
                    self.response_bytes = None;
                }
            }
        } else if result.is_pending()
            && self
                .alarm
                .as_mut()
                .is_some_and(|alarm| alarm.as_mut().poll(cx).is_ready())
        {
            let now = Instant::now();
            self.aborted = now < self.until
                && self
                    .name
                    .as_deref()
                    .is_some_and(|n| self.retries.allow(n, now));
            if self.aborted {
                eprintln!(
                    "YouTube startup retry: {}",
                    self.name.as_deref().unwrap_or_default()
                );
            }
            self.done();
            if self.aborted {
                return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
            }
        }
        result
    }
}
impl AsyncWrite for Startup<'_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut *self.remote).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            self.written(&buf[..n], cx);
            if self.aborted {
                return Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()));
            }
        }
        result
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.remote).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.remote).poll_shutdown(cx)
    }
}

// The same exact TCP exceptions are compiled into the Cudy SNI rules.
// A SOCKS destination alone isn't sufficient: multiple names can share an IP.
fn fragments(record: &[u8], expected: Option<&str>) -> Option<(Vec<u8>, usize)> {
    let payload = record.get(5..)?;
    if !(270..=4096).contains(&record.len())
        || record[0..2] != [22, 3]
        || usize::from(u16::from_be_bytes([record[3], record[4]])) != payload.len()
        || payload[0] != 1
        || payload[1] != 0
        || usize::from(u16::from_be_bytes([payload[2], payload[3]])) + 4 != payload.len()
    {
        return None;
    }
    let mut parser = Acceptor::default();
    parser.read_tls(&mut &record[..]).ok()?;
    let hello = parser.accept().ok()??;
    let hello = hello.client_hello();
    let sni = hello.server_name()?;
    if expected.is_some_and(|name| name != sni)
        || !v2dpi_profile::bundled::dns_rules()["youtubeRegionalTcp"]["domain"]
            .as_array()?
            .iter()
            .any(|name| name == sni)
    {
        return None;
    }

    // Only the TLS record boundaries change. The handshake transcript (including
    // SNI) stays intact. The second write may start within a record.
    let (step, cut) = if record.len() < 1350 {
        (8, 290)
    } else {
        (32, 1250)
    };
    let mut wire = Vec::with_capacity(record.len() * 2);
    for chunk in std::iter::once(&payload[..20]).chain(payload[20..].chunks(step)) {
        wire.extend_from_slice(&record[..3]);
        wire.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
        wire.extend_from_slice(chunk);
    }
    Some((wire, cut))
}

// Don't wait for client data on server-first connections. Bound the wait for
// a partial record and forward the original prefix on timeout, EOF or mismatch.
async fn first_write(client: &mut TcpStream, startup: &mut Startup<'_>) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut prefix = Vec::with_capacity(4096);
    tokio::select! {
        result = startup.remote.readable() => return result,
        result = client.read_buf(&mut prefix) => { result?; },
    }
    if prefix.first() != Some(&22) {
        return startup.write_all(&prefix).await;
    }

    // read_buf is cancellation-safe. Never collect more than the first record
    // after the initial read, even when the client sends early data.
    let complete = async {
        loop {
            let size = if prefix.len() < 5 {
                5
            } else {
                5 + usize::from(u16::from_be_bytes([prefix[3], prefix[4]]))
            };
            if size > 4096 || prefix.len() >= size {
                return Ok::<_, io::Error>(size);
            }
            if (&mut *client)
                .take((size - prefix.len()) as u64)
                .read_buf(&mut prefix)
                .await?
                == 0
            {
                return Ok(0);
            }
        }
    };
    let size = tokio::select! {
        result = startup.remote.readable() => {result?; 0},
        result = complete => result?,
        _ = tokio::time::sleep(Duration::from_millis(300)) => 0,
    };
    if let Some((wire, cut)) = prefix
        .get(..size)
        .and_then(|record| fragments(record, startup.name.as_deref()))
    {
        startup.write_all(&wire[..cut]).await?;
        tokio::time::sleep(Duration::from_millis(2)).await;
        startup.write_all(&wire[cut..]).await?;
        startup.write_all(&prefix[size..]).await
    } else {
        startup.write_all(&prefix).await
    }
}

pub(super) async fn relay(
    client: &mut TcpStream,
    remote: &mut TcpStream,
    host: &Host,
    retries: &YouTubeRetries,
) -> io::Result<()> {
    let name = match host {
        Host::Domain(n) if regional(n) => Some(n.clone()),
        _ => None,
    };
    let mut startup = Startup {
        remote,
        retries,
        until: Instant::now() + STARTUP,
        hello: name.is_none().then(Acceptor::default),
        name,
        inspected: 0,
        records: Default::default(),
        heard_server: false,
        response_bytes: None,
        alarm: None,
        aborted: false,
    };
    let result = async {
        first_write(client, &mut startup).await?;
        tokio::io::copy_bidirectional(client, &mut startup).await
    }
    .await;
    if startup.aborted {
        SockRef::from(&*startup.remote).set_linger(Some(Duration::ZERO))?;
        SockRef::from(&*client).set_linger(Some(Duration::ZERO))?;
    }
    result.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    const EDGE: &str = "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com";

    #[test]
    fn matches_only_tested_cache_groups() {
        assert!(regional(EDGE));
        for name in [
            "www.youtube.com",
            "rr4---sn-f5fz7n7s.googlevideo.com",
            "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com.example.com",
            "rr---sn-gvnuxaxjvh-3gg6.googlevideo.com",
        ] {
            assert!(!regional(name));
        }
        let mut records = Records::default();
        assert!(!records.written(&[23, 3]));
        assert!(!records.written(&[3, 1, 44]));
        assert!(!records.written(&[0; 299]));
        assert!(records.written(&[0]));
    }

    #[test]
    fn only_independent_stalls_skip_exactly_three_future_starts() {
        let retries = YouTubeRetries::default();
        let now = Instant::now();
        assert!(retries.allow(EDGE, now));
        assert!(!retries.allow(EDGE, now + SILENCE));
        assert!(retries.exclusions().is_empty());
        assert!(!retries.skip(EDGE));
        assert!(retries.allow(EDGE, now + STARTUP));
        assert!(!retries.allow(EDGE, now + 2 * STARTUP));
        for n in (1..=3).rev() {
            assert_eq!(retries.exclusions()[EDGE], n);
            assert!(!retries.skip("rr3---sn-gvnuxaxjvh-3gg6.googlevideo.com"));
            assert!(retries.skip(EDGE));
        }
        assert!(!retries.skip(EDGE));
        assert!(retries.exclusions().is_empty());
        assert!(retries.allow(EDGE, now + 3 * STARTUP));
        assert!(retries.exclusions().is_empty());
    }

    #[test]
    fn expiration_separates_old_stalls_and_limits_skips_even_without_polling() {
        let first = Instant::now();
        for delay in [FAILURE_WINDOW, Duration::from_secs(86400)] {
            let r = YouTubeRetries::default();
            r.allow(EDGE, first);
            assert!(r.allow(EDGE, first + delay));
            let snap = r.snapshot();
            assert!(snap.exclusions.is_empty());
            assert_eq!(snap.stats[EDGE].retries, 2);
            assert_eq!(snap.stats[EDGE].exclusions, 0);
            assert_eq!(snap.events[0].kind, Decision::Retry);
            assert_eq!(snap.events[1].kind, Decision::Expire);
            assert_eq!(snap.events[1].remaining, 0);
        }

        let r = YouTubeRetries::default();
        let second = first + FAILURE_WINDOW - Duration::from_millis(1);
        assert!(r.allow(EDGE, first));
        assert!(r.allow(EDGE, second));
        assert_eq!(r.exclusions()[EDGE], SKIPS);
        assert!(r.skip_at(EDGE, second + EXCLUSION_TTL - Duration::from_millis(1)));
        assert!(!r.skip_at(EDGE, second + EXCLUSION_TTL));
        let snap = r.snapshot();
        assert_eq!(snap.stats[EDGE].skips, 1);
        assert_eq!(snap.events[0].kind, Decision::Expire);
        assert_eq!(snap.events[0].remaining, 2);
        assert!(snap.recorded.is_empty());
        assert!(snap.exclusions.is_empty());
        assert!(r.allow(EDGE, second + EXCLUSION_TTL));
        assert!(r.exclusions().is_empty());
    }

    #[test]
    fn snapshot_expires_stale_records_after_sleep_without_touching_other_hosts() {
        let r = YouTubeRetries::default();
        let now = Instant::now();
        let other = "rr3---sn-gvnuxaxjvh-3gg6.googlevideo.com";
        r.allow(EDGE, now - STARTUP);
        r.allow(EDGE, now);
        r.allow(other, now);
        r.0.lock()
            .unwrap()
            .caches
            .get_mut(EDGE)
            .unwrap()
            .recorded_at -= 60_000;
        let snap = r.snapshot();
        assert!(snap.exclusions.is_empty());
        assert_eq!(snap.recorded.len(), 1);
        assert!(snap.recorded.contains_key(other));
        assert_eq!(snap.events[0].kind, Decision::Expire);
        assert_eq!(snap.events[0].remaining, SKIPS);
        assert_eq!(r.snapshot().events, snap.events);
        r.0.lock()
            .unwrap()
            .caches
            .get_mut(other)
            .unwrap()
            .recorded_at -= 120_000;
        assert!(r.snapshot().recorded.is_empty());
        assert_eq!(r.snapshot().events[0].remaining, 0);
    }

    #[test]
    fn state_is_bounded_and_can_be_cleared_per_cache() {
        let retries = YouTubeRetries::default();
        let now = Instant::now();
        assert!(retries.allow(EDGE, now));
        assert!(retries.allow(EDGE, now + STARTUP));
        for n in 3..80 {
            retries.allow(&format!("rr{n}---sn-gvnuxaxjvh-3gg6.googlevideo.com"), now);
        }
        assert_eq!(retries.0.lock().unwrap().caches.len(), MAX_CACHES);
        assert!(YouTubeRetries::default().exclusions().is_empty());
        assert_eq!(retries.exclusions().len(), 1);
        retries.clone().restore(EDGE);
        assert!(!retries.skip(EDGE));
    }

    #[test]
    fn a_restore_command_cannot_clear_the_entire_history_or_statistics() {
        let r = YouTubeRetries::default();
        r.allow(EDGE, Instant::now());
        let before = r.snapshot();
        for host in ["stats", "clear", "clearHistory", "clearStatistics"] {
            let action = YouTubeCommand::Restore { host: host.into() };
            let json = serde_json::to_string(&action).unwrap();
            let decoded = serde_json::from_str(&json).unwrap();
            assert_eq!(action, decoded);
            r.apply(decoded);
            assert_eq!(r.snapshot(), before);
        }
        r.apply(YouTubeCommand::ClearHistory);
        let cleared = r.snapshot();
        assert!(cleared.events.is_empty());
        assert_eq!(cleared.stats, before.stats);
        r.apply(YouTubeCommand::ClearStatistics);
        assert!(r.snapshot().stats.is_empty());
        assert_eq!(r.snapshot().recorded, before.recorded);
        r.apply(YouTubeCommand::Restore { host: EDGE.into() });
        assert!(r.snapshot().recorded.is_empty());
    }

    #[test]
    fn history_explains_decisions_and_clear_does_not_restore() {
        let r = YouTubeRetries::default();
        let start = Instant::now();
        r.allow(EDGE, start);
        r.allow(EDGE, start + STARTUP);
        assert!(r.skip(EDGE));
        let snap = r.snapshot();
        assert_eq!(
            snap.events.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [Decision::Skip, Decision::Exclude, Decision::Retry]
        );
        assert_eq!(snap.events[0].remaining, 2);
        assert!(snap.recorded[EDGE] <= timestamp());
        r.clear_history();
        assert!(r.snapshot().events.is_empty());
        assert_eq!(r.exclusions()[EDGE], 2);
        r.restore(EDGE);
        assert_eq!(r.snapshot().events[0].kind, Decision::Restore);
        for i in 0..100 {
            r.traffic(&format!("rr{i}---sn-hxb54vo-3gg6.googlevideo.com"), SILENCE);
        }
        assert_eq!(r.snapshot().events.len(), MAX_EVENTS);
        assert!(serde_json::to_vec(&r.snapshot()).unwrap().len() < 16384);
    }

    #[test]
    fn first_failure_can_be_inspected_and_reset_after_history_is_cleared() {
        let r = YouTubeRetries::default();
        r.allow(EDGE, Instant::now());
        r.clear_history();
        let state = r.snapshot();
        assert!(state.events.is_empty() && state.exclusions.is_empty());
        assert!(state.recorded[EDGE] <= timestamp());
        r.restore(EDGE);
        assert!(r.snapshot().recorded.is_empty());
        assert_eq!(r.snapshot().events[0].kind, Decision::Reset);
    }

    #[test]
    fn statistics_never_change_retry_or_exclusion_policy() {
        let retries = YouTubeRetries::default();
        for _ in 0..3 {
            retries.traffic(EDGE, SILENCE);
        }
        let start = Instant::now();
        assert!(retries.allow(EDGE, start));
        retries.clear_statistics();
        retries.clear_history();
        assert!(!retries.allow(EDGE, start + STARTUP / 2));
        assert!(retries.allow(EDGE, start + STARTUP));
        assert_eq!(retries.exclusions()[EDGE], 3);
        retries.traffic(EDGE, SILENCE);
        assert!(retries.snapshot().recorded.is_empty());
        assert_eq!(retries.snapshot().stats[EDGE].starts, 1);
    }

    async fn sockets() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let (out, inc) = tokio::join!(
            TcpStream::connect(listener.local_addr().unwrap()),
            listener.accept()
        );
        (out.unwrap(), inc.unwrap().0)
    }

    fn padded_hello(name: &str, size: usize) -> Vec<u8> {
        // Use ALPN to vary the length without relying on fixed ClientHello offsets.
        use tokio_rustls::rustls::{self, ClientConnection};
        let mut config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
        config.alpn_protocols = vec![vec![b'a'; 128]; size];
        let mut client =
            ClientConnection::new(config.into(), name.to_owned().try_into().unwrap()).unwrap();
        let mut bytes = Vec::new();
        client.write_tls(&mut bytes).unwrap();
        bytes
    }

    fn hello(name: &str) -> Vec<u8> {
        padded_hello(name, 0)
    }

    #[test]
    fn only_complete_matching_cache_hellos_are_reframed() {
        let wire = padded_hello(EDGE, 2);
        for n in 0..wire.len() {
            assert!(fragments(&wire[..n], None).is_none());
        }
        assert!(fragments(&wire, Some("rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com")).is_none());
        for name in [
            "rr3---sn-gvnuxaxjvh-3gg6.googlevideo.com",
            "rr2---sn-gvnuxaxjvh-3ggl.googlevideo.com",
            "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com.example.org",
        ] {
            assert!(fragments(&padded_hello(name, 2), None).is_none());
        }
        for name in v2dpi_profile::bundled::dns_rules()["youtubeRegionalTcp"]["domain"]
            .as_array()
            .unwrap()
        {
            let name = name.as_str().unwrap();
            assert!(regional(name));
            for (size, step, cut) in [(2, 8, 290), (14, 32, 1250)] {
                let wire = padded_hello(name, size);
                let (parts, first) = fragments(&wire, Some(name)).unwrap();
                assert_eq!(first, cut);
                let mut payload = Vec::new();
                let mut rest = parts.as_slice();
                while !rest.is_empty() {
                    assert_eq!(&rest[..3], &wire[..3]);
                    let len = u16::from_be_bytes([rest[3], rest[4]]) as usize;
                    let want = if payload.is_empty() { 20 } else { step };
                    assert_eq!(len, want.min(wire.len() - 5 - payload.len()));
                    payload.extend_from_slice(&rest[5..5 + len]);
                    rest = &rest[5 + len..];
                }
                assert_eq!(payload, &wire[5..]);
            }
        }
    }

    #[tokio::test]
    async fn split_reads_keep_the_following_record_and_stream_intact() {
        let retries = YouTubeRetries::default();
        for host in [
            Host::Ip(std::net::Ipv4Addr::LOCALHOST),
            Host::Domain(EDGE.into()),
        ] {
            let (mut browser, mut client) = sockets().await;
            let (mut remote, mut edge) = sockets().await;
            let forward = relay(&mut client, &mut remote, &host, &retries);
            let exchange = async {
                let mut wire = padded_hello(EDGE, 14);
                let (mut expected, _) = fragments(&wire, None).unwrap();
                let tail = [23, 3, 3, 0, 3, 1, 2, 3];
                expected.extend_from_slice(&tail);
                wire.extend_from_slice(&tail);
                browser.write_all(&wire[..2]).await.unwrap();
                tokio::time::sleep(Duration::from_millis(10)).await;
                browser.write_all(&wire[2..]).await.unwrap();
                let mut actual = vec![0; expected.len()];
                edge.read_exact(&mut actual).await.unwrap();
                assert_eq!(actual, expected);
                edge.write_u8(42).await.unwrap();
                assert_eq!(browser.read_u8().await.unwrap(), 42);
                drop(edge);
                drop(browser);
            };
            tokio::time::timeout(Duration::from_secs(2), async {
                let (result, ()) = tokio::join!(forward, exchange);
                result.unwrap();
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn excluded_domain_skips_dns_and_ip_only_streams_use_the_exact_sni() {
        use crate::tests::{request_address, start, test_pool};
        let mut pool = test_pool();
        Arc::get_mut(&mut pool)
            .unwrap()
            .config
            .youtube_startup_retry = true;
        let retries = &pool.youtube_retries;
        let now = Instant::now();
        retries.allow(EDGE, now - STARTUP);
        retries.allow(EDGE, now);
        let (stop, server, port) = start(pool.clone()).await;
        let mut address = vec![3, EDGE.len() as u8];
        address.extend_from_slice(EDGE.as_bytes());
        address.extend_from_slice(&443u16.to_be_bytes());
        let (_, reply) = request_address(port, 1, &address).await;
        assert_eq!(reply[1], 4);
        assert_eq!(pool.ports.lock().unwrap().next, pool.config.port_start);
        assert_eq!(retries.exclusions()[EDGE], 2);
        stop.send(true).unwrap();
        server.await.unwrap().unwrap();

        let (mut browser, mut client) = sockets().await;
        let (mut remote, _edge) = sockets().await;
        let host = Host::Ip(std::net::Ipv4Addr::LOCALHOST);
        browser.write_all(&hello(EDGE)).await.unwrap();
        let err = tokio::time::timeout(
            Duration::from_secs(2),
            relay(&mut client, &mut remote, &host, retries),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(retries.exclusions()[EDGE], 1);
    }

    // Exercise the actual TCP relay on random loopback ports, including IP-only
    // SOCKS requests, a fragmented ClientHello, the retry and a streaming flow.
    #[tokio::test]
    async fn startup_only_resets_the_first_silent_edge_request() {
        let retries = YouTubeRetries::default();
        for (name, streaming, expect_reset) in [
            (EDGE, false, true),
            (EDGE, false, false),
            ("rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com", true, false),
            ("rr4---sn-f5fz7n7s.googlevideo.com", false, false),
        ] {
            if streaming {
                assert!(retries.allow(name, Instant::now() - STARTUP));
            }
            let (mut browser, mut client) = sockets().await;
            let (mut remote, mut edge) = sockets().await;
            let host = Host::Ip(std::net::Ipv4Addr::LOCALHOST);
            let forward = relay(&mut client, &mut remote, &host, &retries);
            let exchange = async {
                let wire = padded_hello(name, 14);
                for part in wire.chunks(7) {
                    browser.write_all(part).await.unwrap();
                }
                let expected = if name == EDGE {
                    fragments(&wire, None).unwrap().0
                } else {
                    wire
                };
                let mut copy = vec![0; expected.len()];
                edge.read_exact(&mut copy).await.unwrap();
                assert_eq!(copy, expected);
                edge.write_u8(1).await.unwrap();
                assert_eq!(browser.read_u8().await.unwrap(), 1);
                let mut request = vec![0; 325];
                request[..5].copy_from_slice(&[23, 3, 3, 1, 64]);
                browser.write_all(&request).await.unwrap();
                edge.read_exact(&mut vec![0; 325]).await.unwrap();
                if streaming {
                    edge.write_all(&vec![1; STREAMING]).await.unwrap();
                    browser.read_exact(&mut vec![0; STREAMING]).await.unwrap();
                    browser.write_all(&request).await.unwrap();
                    edge.read_exact(&mut vec![0; 325]).await.unwrap();
                }
                tokio::time::sleep(SILENCE + Duration::from_millis(150)).await;
                if !expect_reset {
                    edge.write_u8(2).await.unwrap();
                    assert_eq!(browser.read_u8().await.unwrap(), 2);
                }
                drop(edge);
                drop(browser);
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(forward, exchange)
            })
            .await
            .unwrap();
            if streaming {
                assert!(!retries.0.lock().unwrap().caches.contains_key(name));
            }
            if expect_reset {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut)
            } else {
                result.unwrap()
            }
        }
    }
}
