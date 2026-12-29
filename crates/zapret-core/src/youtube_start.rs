//! Handle TLS and measure delivery for selected YouTube caches.
//! Only regional caches can accumulate exclusions after a silent start.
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
const HOME_SILENCE: Duration = Duration::from_millis(1900);
const REGIONAL_REPLY: Duration = Duration::from_millis(4200);
// The observed browser sent a 911 byte preflight, then ~3.5 KiB in two
// application records. Keep probes out of the retry-only policy.
const MEDIA_REQUEST: usize = 2560;
const STREAMING: usize = 16 * 1024;
const SLOW_EDGE: &str = "rr1---sn-hxb54vo-3gg6.googlevideo.com";

fn cache_group(name: &str) -> Option<&str> {
    let (number, group) = name
        .strip_prefix("rr")?
        .strip_suffix(".googlevideo.com")?
        .split_once("---sn-")?;
    ((1..=2).contains(&number.len()) && number.bytes().all(|c| c.is_ascii_digit())).then_some(group)
}

fn regional(name: &str) -> bool {
    matches!(
        cache_group(name),
        Some("gvnuxaxjvh-3gg6" | "gvnuxaxjvh-3ggl" | "gvnuxaxjvh-3ggz" | "hxb54vo-3gg6")
    )
}

// These caches are already allowed by DNS. They never accumulate exclusions.
fn compact_hello(name: &str) -> bool {
    if matches!(name, SLOW_EDGE | "rr1---sn-aj5goc-5x.googlevideo.com") {
        return true;
    }
    cache_group(name).is_some_and(|group| {
        v2dpi_profile::bundled::dns_rules()["youtubeTls"]["groups"]
            .as_array()
            .is_some_and(|groups| groups.iter().any(|g| g == group))
    })
}

fn measured(name: &str) -> bool {
    regional(name) || compact_hello(name)
}

// These caches can be the only server still delivering media. A slow
// response must not suppress the next three connections to that server.
fn retry_only_delay(name: &str) -> Option<Duration> {
    match cache_group(name)? {
        "8ph2xajvh-3ggl" | "8ph2xajvh-3ggs" => Some(HOME_SILENCE),
        _ if name == SLOW_EDGE => Some(REGIONAL_REPLY),
        _ => None,
    }
}

fn request_timeout(name: &str, unanswered: usize) -> Option<Duration> {
    if let Some(wait) = retry_only_delay(name) {
        return (unanswered >= MEDIA_REQUEST).then_some(wait);
    }
    regional(name).then_some(SILENCE)
}

pub(super) fn candidate(host: &Host) -> bool {
    match host {
        Host::Domain(name) => {
            measured(name) || multi_address(name) || name.parse::<std::net::Ipv4Addr>().is_ok()
        }
        Host::Ip(_) => true,
    }
}

fn tcp_rule(name: &str) -> Option<&'static serde_json::Value> {
    v2dpi_profile::bundled::dns_rules()["youtubeTcpFallback"]
        .as_array()?
        .iter()
        .find(|rule| rule["domain"] == name)
}

// For the site itself only use addresses from its own DNS answer.
pub(super) fn multi_address(name: &str) -> bool {
    tcp_rule(name).is_some_and(|rule| rule.get("alternate").is_none())
}

// Only an explicitly tested pair may share the same signed media request.
// No inference from an IP address, a probe, or other members of the group.
pub(super) fn tcp_fallback(host: &Host) -> Option<&'static str> {
    let Host::Domain(name) = host else {
        return None;
    };
    tcp_rule(name)?["alternate"].as_str()
}

// The site may yield eight addresses. Bound the total retry time, and
// give a previously tested media host more time before trying another.
pub(super) const ADDRESS_DELAY: Duration = Duration::from_millis(350);
pub(super) const CACHE_DELAY: Duration = Duration::from_millis(1200);

// A stalled SYN can outlive the player's first attempt (~5.4s). Give the
// original address a head start, then race TCP setup only. No TLS or HTTP
// data has been sent yet. Dropping the losing connection releases its lease.
pub(super) async fn connect_first<T, E>(
    delay: Duration,
    primary: impl Future<Output = Result<T, E>>,
    spare: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    tokio::pin!(primary);
    match tokio::time::timeout(delay, &mut primary).await {
        Ok(Ok(stream)) => return Ok(stream),
        Ok(Err(error)) => return spare.await.or(Err(error)),
        Err(_) => {}
    }
    tokio::pin!(spare);
    tokio::select! {
        biased;
        result = &mut primary => match result {
            Ok(stream) => Ok(stream),
            Err(error) => spare.await.or(Err(error)),
        },
        result = &mut spare => match result {
            Ok(stream) => Ok(stream),
            Err(_) => primary.await,
        },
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
    individual_retries: BTreeMap<String, Instant>,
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
        self.individual_retries
            .retain(|_, last| now.saturating_duration_since(*last) < STARTUP);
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
        if retry_only_delay(name).is_some() {
            // A silent request can be followed by a fast one on this cache.
            // Let the player choose again, without ever skipping a future start.
            if state.individual_retries.contains_key(name)
                || state.individual_retries.len() >= MAX_CACHES
            {
                return false;
            }
            state.individual_retries.insert(name.into(), now);
            let sample = state.sample(name, now);
            sample.values.retries = sample.values.retries.saturating_add(1);
            state.record(name, Decision::Retry, 0);
            return true;
        }
        if !regional(name) {
            return false;
        }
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
    unanswered: usize,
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
                let size = usize::from(u16::from_be_bytes([self.header[3], self.header[4]]));
                if self.header[0] == 23 && self.header[1] == 3 && size >= 300 {
                    request = true;
                    self.unanswered = self.unanswered.saturating_add(size);
                }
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
                            .filter(|s| measured(s))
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
        if request && self.heard_server && self.alarm.is_none() {
            let Some(name) = self.name.as_deref() else {
                return;
            };
            self.response_bytes.get_or_insert(0);
            let Some(silence) = request_timeout(name, self.records.unanswered) else {
                return;
            };
            let deadline = Instant::now() + silence;
            if deadline >= self.until {
                self.done();
                return;
            }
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
            self.records.unanswered = 0;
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
    let compact = compact_hello(sni) || multi_address(sni);
    // The catalog sends all four regional groups to TCP. The legacy list of
    // individual names is still used by clients without group support.
    if expected.is_some_and(|name| name != sni) || !(compact || regional(sni)) {
        return None;
    }

    // Only the TLS record boundaries change. The handshake transcript (including
    // SNI) stays intact. The second write may start within a record.
    // The additional pools can stall on 32-byte records even with a large
    // ClientHello. Keep the existing split for other regional exceptions.
    let (step, cut) = if compact || record.len() < 1350 {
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

// Bound the wait for a partial record. Only the original destination can
// receive an unrecognised prefix or speak before the client.
async fn first_write(
    client: &mut TcpStream,
    startup: &mut Startup<'_>,
    expected: Option<&str>,
    via_spare: bool,
) -> io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // Never pass a different name, plaintext, or an incomplete ClientHello
    // to the spare. The normal destination keeps its transparent behaviour.
    let mismatch = || io::Error::new(io::ErrorKind::InvalidData, "Expected cache SNI");
    if via_spare && expected.is_none() {
        return Err(mismatch());
    }
    let mut prefix = Vec::with_capacity(4096);
    tokio::select! {
        result = startup.remote.readable() => return if via_spare { Err(mismatch()) } else { result },
        result = client.read_buf(&mut prefix) => { result?; },
    }
    if prefix.first() != Some(&22) {
        if via_spare {
            return Err(mismatch());
        }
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
        .and_then(|record| fragments(record, expected))
    {
        // For a named compact cache, only record traffic after SNI matched.
        // With an IP destination, written() learns the name from TLS instead.
        if startup.name.is_none() {
            startup.name = expected.filter(|name| measured(name)).map(str::to_owned);
        }
        startup.write_all(&wire[..cut]).await?;
        tokio::time::sleep(Duration::from_millis(2)).await;
        startup.write_all(&wire[cut..]).await?;
        startup.write_all(&prefix[size..]).await
    } else if via_spare {
        Err(mismatch())
    } else {
        startup.write_all(&prefix).await
    }
}

pub(super) async fn relay(
    client: &mut TcpStream,
    remote: &mut TcpStream,
    host: &Host,
    retries: &YouTubeRetries,
    via_spare: bool,
) -> io::Result<()> {
    let expected = match host {
        Host::Domain(n) if n.parse::<std::net::Ipv4Addr>().is_err() => Some(n.as_str()),
        _ => None,
    };
    let name = expected.filter(|n| regional(n)).map(str::to_owned);
    let mut startup = Startup {
        remote,
        retries,
        until: Instant::now() + STARTUP,
        hello: expected.is_none().then(Acceptor::default),
        name,
        inspected: 0,
        records: Default::default(),
        heard_server: false,
        response_bytes: None,
        alarm: None,
        aborted: false,
    };
    let result = async {
        first_write(client, &mut startup, expected, via_spare).await?;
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
    const EDGE_PRIMARY: &str = "rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com";
    const EDGE: &str = "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com";
    const HOME: &str = "rr3---sn-8ph2xajvh-3ggl.googlevideo.com";
    const WORK_EDGE: &str = "rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com";
    const TCP_PAIRS: [(&str, &str); 2] = [
        (WORK_EDGE, "rr6---sn-gvnuxaxjvh-3ggz.googlevideo.com"),
        (EDGE_PRIMARY, EDGE),
    ];

    #[test]
    fn site_uses_its_own_addresses_and_does_not_count_as_a_cache() {
        let site = "www.youtube.com";
        assert!(multi_address(site));
        assert!(candidate(&Host::Domain(site.into())));
        assert!(!measured(site));
        assert_eq!(tcp_fallback(&Host::Domain(site.into())), None);
        for name in [
            WORK_EDGE,
            "youtube.com",
            "m.youtube.com",
            "www.youtube.com.example.org",
        ] {
            assert!(!multi_address(name));
        }
        let hello = padded_hello(site, 14);
        assert_eq!(fragments(&hello, Some(site)).unwrap().1, 290);
        assert!(fragments(&hello, Some(WORK_EDGE)).is_none());
    }

    #[test]
    fn only_verified_cache_pairs_have_a_one_way_tcp_spare() {
        for (primary, spare) in TCP_PAIRS {
            assert_eq!(tcp_fallback(&Host::Domain(primary.into())), Some(spare));
            assert_eq!(tcp_fallback(&Host::Domain(spare.into())), None);
            assert!(!multi_address(primary));
            assert!(regional(primary));
            assert_eq!(cache_group(primary), cache_group(spare));
        }
        for name in [
            HOME,
            "rr1---sn-hxb54vo-3gg6.googlevideo.com",
            "rr3---sn-gvnuxaxjvh-3gg6.googlevideo.com",
            "rr1---sn-gvnuxaxjvh-3gg6.c.youtube.com",
            "rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com.example.org",
            "rr4---sn-gvnuxaxjvh-3ggz.googlevideo.com",
            "rr5---sn-gvnuxaxjvh-3ggz.c.youtube.com",
            "rr5---sn-gvnuxaxjvh-3ggz.googlevideo.com.example.org",
        ] {
            assert_eq!(tcp_fallback(&Host::Domain(name.into())), None);
        }
        assert_eq!(tcp_fallback(&Host::Ip(std::net::Ipv4Addr::LOCALHOST)), None);
    }

    #[tokio::test]
    async fn successful_dials_do_not_query_a_spare_and_errors_preserve_the_first_cause() {
        use std::future::ready;
        let direct = connect_first(CACHE_DELAY, ready(Ok::<_, u8>(1)), async {
            panic!("a working primary must not trigger a second lookup")
        });
        assert_eq!(direct.await, Ok(1));
        assert_eq!(
            connect_first(ADDRESS_DELAY, ready(Err(2)), ready(Ok(3))).await,
            Ok(3)
        );
        assert_eq!(
            connect_first(CACHE_DELAY, ready(Err(2)), ready(Err::<u8, _>(4))).await,
            Err(2)
        );
    }

    #[tokio::test]
    async fn slow_tcp_setup_keeps_both_attempts_until_one_succeeds() {
        let start = Instant::now();
        let spare = connect_first(CACHE_DELAY, std::future::pending(), async {
            assert!(start.elapsed() >= CACHE_DELAY);
            Ok::<_, u8>(2)
        });
        let (ready, wait) = tokio::sync::oneshot::channel();
        let original = connect_first(ADDRESS_DELAY, async { wait.await.map_err(|_| 0) }, async {
            assert!(start.elapsed() >= ADDRESS_DELAY);
            ready.send(1).unwrap();
            Err(3)
        });
        let results = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(spare, original)
        })
        .await
        .unwrap();
        assert_eq!(results, (Ok(2), Ok(1)));
    }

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
    fn slow_regional_streams_never_block_a_followup_connection() {
        let name = SLOW_EDGE;
        assert!(regional(name));
        assert!(compact_hello(name));
        let neighbor = "rr2---sn-hxb54vo-3gg6.googlevideo.com";
        assert_eq!(request_timeout(neighbor, MEDIA_REQUEST), Some(SILENCE));
        assert!(!compact_hello(neighbor));
        assert_eq!(request_timeout(name, MEDIA_REQUEST - 1), None);
        assert_eq!(request_timeout(name, MEDIA_REQUEST), Some(REGIONAL_REPLY));
        assert_eq!(request_timeout(EDGE, MEDIA_REQUEST), Some(SILENCE));
        assert_eq!(request_timeout(HOME, MEDIA_REQUEST), Some(HOME_SILENCE));
        let history = YouTubeRetries::default();
        let now = Instant::now();
        for start in [now, now + STARTUP, now + STARTUP * 2] {
            assert!(history.allow(name, start));
            assert!(!history.allow(name, start + REGIONAL_REPLY));
            assert!(!history.skip_at(name, start + REGIONAL_REPLY));
        }
        let status = history.snapshot();
        assert!(status.exclusions.is_empty() && status.recorded.is_empty());
        assert_eq!(status.stats[name].retries, 3);
        assert_eq!(status.stats[name].skips, 0);
    }

    #[test]
    fn backup_uses_compact_records_for_its_exact_server_name_only() {
        let name = "rr1---sn-aj5goc-5x.googlevideo.com";
        assert!(candidate(&Host::Domain(name.into())));
        assert!(compact_hello(name));
        assert_eq!(request_timeout(name, MEDIA_REQUEST), None);
        let wire = padded_hello(name, 14);
        let (parts, cut) = fragments(&wire, Some(name)).unwrap();
        assert_eq!(cut, 290);
        assert_eq!(&parts[28..30], &[0, 8]);
        for other in [
            "rr2---sn-aj5goc-5x.googlevideo.com",
            "rr1---sn-aj5goc-5x.c.youtube.com",
            "rr1---sn-aj5goc-5x.googlevideo.com.example.org",
        ] {
            assert!(!compact_hello(other));
            assert!(fragments(&wire, Some(other)).is_none());
            assert!(fragments(&padded_hello(other, 14), None).is_none());
        }
    }

    #[test]
    fn a_home_retry_never_excludes_the_host_or_its_backup() {
        let retries = YouTubeRetries::default();
        let now = Instant::now();
        let backup = "rr6---sn-ug5onuxaxjvh-n8v6.googlevideo.com";
        assert!(retries.allow(HOME, now));
        assert!(!retries.allow(HOME, now + HOME_SILENCE));
        assert!(retries.allow(HOME, now + STARTUP));
        assert!(!retries.allow(backup, now + STARTUP));
        assert!(!retries.skip_at(HOME, now + STARTUP));
        let status = retries.snapshot();
        assert!(status.exclusions.is_empty() && status.recorded.is_empty());
        assert_eq!(status.stats[HOME].retries, 2);
        assert_eq!(status.stats[HOME].exclusions, 0);
        assert!(!status.stats.contains_key(backup));
        retries.clear_statistics();
        retries.clear_history();
        assert!(!retries.allow(HOME, now + STARTUP + HOME_SILENCE));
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
    fn home_caches_reframe_only_their_own_sni_and_do_not_join_regional_retries() {
        for name in [
            HOME,
            "rr12---sn-8ph2xajvh-3ggl.googlevideo.com",
            "rr1---sn-ug5onuxaxjvh-n8v6.googlevideo.com",
            "rr2---sn-8ph2xajvh-3ggs.googlevideo.com",
            "rr4---sn-8ph2xajvh-8vbl.googlevideo.com",
        ] {
            assert!(candidate(&Host::Domain(name.into())));
            assert!(!regional(name));
            for size in [2, 14] {
                let wire = padded_hello(name, size);
                let (parts, cut) = fragments(&wire, Some(name)).unwrap();
                assert_eq!(cut, 290);
                assert_eq!(&parts[3..5], &[0, 20]);
                assert_eq!(&parts[28..30], &[0, 8]);
                assert_eq!(fragments(&wire, None), Some((parts, cut)));
                assert!(fragments(&wire, Some(EDGE)).is_none());
            }
        }
        for name in [
            "r3---sn-8ph2xajvh-3ggl.googlevideo.com",
            "rr---sn-8ph2xajvh-3ggl.googlevideo.com",
            "rr123---sn-8ph2xajvh-3ggl.googlevideo.com",
            "rrx---sn-8ph2xajvh-3ggl.googlevideo.com",
            "rr3---sn-8ph2xajvh-3ggl.c.youtube.com",
            "rr3---sn-8ph2xajvh-3ggl.googlevideo.com.example.org",
            "rr4---sn-aj5go5-53.googlevideo.com",
        ] {
            assert!(!candidate(&Host::Domain(name.into())));
            assert!(fragments(&padded_hello(name, 14), None).is_none());
        }
    }

    #[test]
    fn only_complete_matching_cache_hellos_are_reframed() {
        let wire = padded_hello(EDGE, 2);
        for n in 0..wire.len() {
            assert!(fragments(&wire[..n], None).is_none());
        }
        assert!(fragments(&wire, Some("rr1---sn-gvnuxaxjvh-3gg6.googlevideo.com")).is_none());
        for name in [
            "rr3---sn-gvnuxaxjvh-3gg7.googlevideo.com",
            "rr123---sn-gvnuxaxjvh-3ggz.googlevideo.com",
            "r6---sn-gvnuxaxjvh-3ggz.googlevideo.com",
            "rr2---sn-gvnuxaxjvh-3ggl.c.youtube.com",
            "rr2---sn-gvnuxaxjvh-3gg6.googlevideo.com.example.org",
        ] {
            assert!(fragments(&padded_hello(name, 2), None).is_none());
        }
        for name in [
            "gvnuxaxjvh-3gg6",
            "gvnuxaxjvh-3ggl",
            "gvnuxaxjvh-3ggz",
            "hxb54vo-3gg6",
        ]
        .into_iter()
        .flat_map(|group| (1..=99).map(move |n| format!("rr{n}---sn-{group}.googlevideo.com")))
        {
            let name = name.as_str();
            assert!(regional(name));
            let full = if name == SLOW_EDGE {
                (14, 8, 290)
            } else {
                (14, 32, 1250)
            };
            for (size, step, cut) in [(2, 8, 290), full] {
                let wire = padded_hello(name, size);
                let (parts, first) = fragments(&wire, Some(name)).unwrap();
                assert_eq!(
                    fragments(&wire, None).as_ref().map(|(_, cut)| *cut),
                    Some(cut)
                );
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
    async fn spare_never_receives_plaintext_incomplete_or_mismatched_tls() {
        for (primary, spare) in TCP_PAIRS {
            let host = Host::Domain(primary.into());
            for wire in [b"GET /".to_vec(), vec![22, 3], padded_hello(spare, 14)] {
                let (mut browser, mut client) = sockets().await;
                let (mut remote, mut edge) = sockets().await;
                browser.write_all(&wire).await.unwrap();
                browser.shutdown().await.unwrap();
                let error = relay(
                    &mut client,
                    &mut remote,
                    &host,
                    &YouTubeRetries::default(),
                    true,
                )
                .await
                .unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                drop(remote);
                assert_eq!(edge.read(&mut [0]).await.unwrap(), 0);
            }
        }
    }

    #[tokio::test]
    async fn split_reads_keep_the_following_record_and_stream_intact() {
        for (host, sni) in [
            (Host::Ip(std::net::Ipv4Addr::LOCALHOST), EDGE),
            (Host::Domain(EDGE.into()), EDGE),
            (Host::Ip(std::net::Ipv4Addr::LOCALHOST), HOME),
            (Host::Domain("127.0.0.1".into()), HOME),
            (Host::Domain(HOME.into()), HOME),
            (Host::Domain(HOME.into()), EDGE),
            (Host::Domain(WORK_EDGE.into()), WORK_EDGE),
            (Host::Domain(EDGE_PRIMARY.into()), EDGE_PRIMARY),
        ] {
            let retries = YouTubeRetries::default();
            let mismatch = matches!(&host, Host::Domain(n) if n == HOME && sni != HOME);
            let (mut browser, mut client) = sockets().await;
            let (mut remote, mut edge) = sockets().await;
            let via_spare = matches!(sni, WORK_EDGE | EDGE_PRIMARY);
            let forward = relay(&mut client, &mut remote, &host, &retries, via_spare);
            let exchange = async {
                let mut wire = padded_hello(sni, 14);
                let mut expected = if mismatch {
                    wire.clone()
                } else {
                    fragments(&wire, None).unwrap().0
                };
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
                let mut request = [0; 325];
                request[..5].copy_from_slice(&[23, 3, 3, 1, 64]);
                browser.write_all(&request).await.unwrap();
                edge.read_exact(&mut [0; 325]).await.unwrap();
                edge.write_all(&[1; 171]).await.unwrap();
                browser.read_exact(&mut [0; 171]).await.unwrap();
                assert!(retries.snapshot().stats.is_empty());
                edge.write_all(&vec![1; STREAMING - 171]).await.unwrap();
                browser
                    .read_exact(&mut vec![0; STREAMING - 171])
                    .await
                    .unwrap();
                let snapshot = retries.snapshot();
                if mismatch {
                    assert!(snapshot.stats.is_empty() && snapshot.events.is_empty());
                } else {
                    assert_eq!(snapshot.stats[sni].starts, 1);
                    assert_eq!(snapshot.events[0].host, sni);
                    assert_eq!(snapshot.events[0].kind, Decision::Traffic);
                    assert!(snapshot.exclusions.is_empty());
                }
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
            relay(&mut client, &mut remote, &host, retries, false),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(retries.exclusions()[EDGE], 1);
    }

    // A small successful exchange may precede the request that actually stalls.
    // Record boundaries and TCP writes need not line up.
    #[tokio::test]
    async fn retry_only_edges_wait_for_complete_requests_and_stop_after_data() {
        let backup = "rr6---sn-ug5onuxaxjvh-n8v6.googlevideo.com";
        for (name, sizes, reply_bytes, retry) in [
            (HOME, [1921u16, 1674], 0, true),
            (
                "rr1---sn-8ph2xajvh-3ggs.googlevideo.com",
                [1916, 1794],
                0,
                true,
            ),
            (HOME, [1100, 1000], 0, false),
            (HOME, [1921, 1674], 1, false),
            (HOME, [1921, 1674], STREAMING, false),
            // Same request and no initial reply. A regional edge can still
            // send data after the home deadline but must not wait forever.
            (SLOW_EDGE, [1921, 1674], 0, false),
            (SLOW_EDGE, [1921, 1674], 0, true),
            (backup, [1921, 1674], 0, false),
        ] {
            let retries = YouTubeRetries::default();
            let (mut browser, mut client) = sockets().await;
            let (mut remote, mut edge) = sockets().await;
            let host = Host::Domain(name.into());
            let forward = relay(&mut client, &mut remote, &host, &retries, false);
            let exchange = async {
                let hello = padded_hello(name, 14);
                let wire = fragments(&hello, Some(name)).unwrap().0;
                browser.write_all(&hello).await.unwrap();
                let mut buf = vec![0; wire.len()];
                edge.read_exact(&mut buf).await.unwrap();
                assert_eq!(buf, wire);
                edge.write_u8(1).await.unwrap();
                assert_eq!(browser.read_u8().await.unwrap(), 1);
                for (i, size) in [911, sizes[0], sizes[1]].into_iter().enumerate() {
                    let mut record = vec![0; usize::from(size) + 5];
                    let [hi, lo] = size.to_be_bytes();
                    record[..5].copy_from_slice(&[23, 3, 3, hi, lo]);
                    browser.write_all(&record[..4]).await.unwrap();
                    browser.write_all(&record[4..]).await.unwrap();
                    edge.read_exact(&mut vec![0; record.len()]).await.unwrap();
                    if i == 0 {
                        edge.write_u8(2).await.unwrap();
                        assert_eq!(browser.read_u8().await.unwrap(), 2);
                    }
                }
                if reply_bytes > 0 {
                    edge.write_all(&vec![1; reply_bytes]).await.unwrap();
                    browser.read_exact(&mut vec![0; reply_bytes]).await.unwrap();
                }
                if reply_bytes == STREAMING {
                    let mut more = vec![0; MEDIA_REQUEST + 5];
                    let [hi, lo] = (MEDIA_REQUEST as u16).to_be_bytes();
                    more[..5].copy_from_slice(&[23, 3, 3, hi, lo]);
                    browser.write_all(&more).await.unwrap();
                    edge.read_exact(&mut vec![0; more.len()]).await.unwrap();
                }
                let delay = if retry && name == SLOW_EDGE {
                    REGIONAL_REPLY
                } else {
                    HOME_SILENCE
                };
                tokio::time::sleep(delay + Duration::from_millis(150)).await;
                if !retry {
                    edge.write_u8(3).await.unwrap();
                    assert_eq!(browser.read_u8().await.unwrap(), 3);
                }
                drop(edge);
                drop(browser);
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(6), async {
                tokio::join!(forward, exchange)
            })
            .await
            .unwrap();
            if retry {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
                assert_eq!(retries.snapshot().stats[name].retries, 1);
            } else {
                result.unwrap();
            }
            assert!(retries.snapshot().recorded.is_empty());
        }
    }

    // Exercise the actual TCP relay on random loopback ports, including IP-only
    // SOCKS requests, a fragmented ClientHello, the retry and a streaming flow.
    #[tokio::test]
    async fn startup_only_resets_the_first_silent_edge_request() {
        let retries = YouTubeRetries::default();
        for (name, reframe, streaming, expect_reset) in [
            (EDGE, true, false, true),
            (EDGE, true, false, false),
            (HOME, true, false, false),
            (WORK_EDGE, true, true, false),
            (
                "rr4---sn-gvnuxaxjvh-3ggz.googlevideo.com",
                true,
                true,
                false,
            ),
            ("rr4---sn-f5fz7n7s.googlevideo.com", false, false, false),
        ] {
            if streaming {
                assert!(retries.allow(name, Instant::now() - STARTUP));
            }
            let (mut browser, mut client) = sockets().await;
            let (mut remote, mut edge) = sockets().await;
            let host = Host::Ip(std::net::Ipv4Addr::LOCALHOST);
            let forward = relay(&mut client, &mut remote, &host, &retries, false);
            let exchange = async {
                let wire = padded_hello(name, 14);
                for part in wire.chunks(7) {
                    browser.write_all(part).await.unwrap();
                }
                let expected = if reframe {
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
            if streaming || name == HOME {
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
