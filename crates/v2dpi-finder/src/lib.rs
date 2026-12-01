//! Shared unprivileged discovery engine. The platform supplies an isolated, interface-bound Xray.
mod engine;
mod http;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, Write},
    net::Ipv4Addr,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;
use v2dpi_profile::vless::Node;

pub use v2dpi_profile::finder_sources::FinderSources;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    #[serde(flatten)]
    pub sources: FinderSources,
    pub countries: String,
    pub require_udp: bool,
    pub continuous: bool,
    pub speed_test: bool,
    pub publish: bool,
    pub worker: String,
    pub read_token: String,
    pub write_token: String,
    pub r2: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            sources: FinderSources::default(),
            countries: String::new(),
            require_udp: true,
            continuous: true,
            speed_test: false,
            publish: false,
            worker: String::new(),
            read_token: String::new(),
            write_token: String::new(),
            r2: false,
        }
    }
}
fn https(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)
        .map_err(|_| anyhow::anyhow!("Проверьте HTTPS-адрес источника или Worker"))?;
    ensure!(
        url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none(),
        "Нужен HTTPS-адрес без логина и пароля"
    );
    Ok(url)
}
fn token(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
impl Settings {
    pub fn validate(&self) -> Result<()> {
        self.sources.validate()?;
        ensure!(
            self.country_codes()
                .all(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic())),
            "Страны задаются двухбуквенными кодами, например DE, NL"
        );
        if self.publish {
            let url = https(self.worker.trim())?;
            ensure!(
                url.path() == "/"
                    && url.port_or_known_default() == Some(443)
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "Укажите HTTPS-адрес Worker без пути и параметров"
            );
            ensure!(
                token(&self.write_token)
                    && token(&self.read_token)
                    && self.write_token != self.read_token,
                "Нужны разные ключи чтения и записи Worker по 43 символа"
            );
        }
        Ok(())
    }
    pub fn validate_search(&self) -> Result<()> {
        self.validate()?;
        ensure!(
            self.sources.active().next().is_some(),
            "Добавьте хотя бы одну активную ссылку на вкладке «Источники»"
        );
        Ok(())
    }
    fn country_codes(&self) -> impl Iterator<Item = &str> {
        self.countries
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub uri: String,
    pub name: String,
    pub country: String,
    pub exit_ip: String,
    pub latency_ms: u64,
    pub checked_at: u64,
    pub download_mbps: Option<f64>,
    pub upload_mbps: Option<f64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Report {
    pub phase: String,
    pub candidates: usize,
    pub tested: usize,
    pub sources_failed: usize,
    pub servers: Vec<Server>,
    pub publication: String,
    pub last_failure: String,
    pub error: String,
    pub done: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn public_endpoint(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 0 && c == 0))
}

pub type TunnelAction<'a> = dyn FnMut(u16) -> Result<()> + 'a;
pub type OpenTunnel<'a> = dyn Fn(&Node, bool, &mut TunnelAction<'_>) -> Result<()> + Sync + 'a;

pub fn worker(curl: &Path, udp_helper: &Path, data: &Path, open: &OpenTunnel<'_>) -> Result<()> {
    // The parent owns stdin. Its exit also ends a finder hidden in the menu bar.
    let mut line = String::new();
    use std::io::Read;
    let input = std::io::stdin();
    input.lock().take(2 * 1024 * 1024).read_line(&mut line)?;
    let emit = |report: &Report| -> Result<()> {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer(&mut out, report)?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(())
    };
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stopped.clone();
    std::thread::spawn(move || {
        let mut b = [0];
        let _ = std::io::stdin().read(&mut b);
        flag.store(true, std::sync::atomic::Ordering::Release);
    });
    let result = (|| {
        let settings: Settings =
            serde_json::from_str(&line).context("Не удалось прочитать настройки поиска")?;
        settings.validate_search()?;
        engine::run(&settings, curl, udp_helper, data, open, &stopped, &emit)
    })();
    if let Err(e) = &result {
        emit(&Report {
            error: e.to_string(),
            done: true,
            ..Default::default()
        })?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_or_disabled_sources_can_be_saved_without_starting_search() {
        for text in ["", "# https://example.com/feed"] {
            let settings: Settings = serde_json::from_value(serde_json::json!({
                "sourceText": text, "publicSources": true, "sources": "https://example.com/old", "requireUdp": false
            })).unwrap();
            assert!(settings.validate().is_ok());
            assert!(settings.validate_search().is_err());
            let saved = serde_json::to_value(&settings).unwrap();
            assert_eq!(saved["sourceText"], text);
            assert_eq!(saved["requireUdp"], false);
            assert!(saved.get("publicSources").is_none() && saved.get("sources").is_none());
        }
    }

    #[test]
    fn publisher_requires_a_clean_https_origin_and_distinct_tokens() {
        let mut s = Settings {
            publish: true,
            worker: "https://worker.example.com".into(),
            read_token: "A".repeat(43),
            write_token: "B".repeat(43),
            ..Default::default()
        };
        assert!(s.validate().is_ok());
        for invalid in [
            "http://worker.example.com",
            "https://x@example.com",
            "https://example.com/s/token",
            "https://example.com:8443",
            "https://example.com?k=v",
        ] {
            s.worker = invalid.into();
            assert!(s.validate().is_err());
        }
        s.worker = "https://worker.example.com".into();
        s.read_token = s.write_token.clone();
        assert!(s.validate().is_err());
        s.publish = false;
        assert!(s.validate().is_ok());
    }
    #[test]
    fn remote_catalogues_cannot_use_loopback_or_private_addresses() {
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "100.64.0.1",
            "224.2.2.2",
            "192.0.2.1",
        ] {
            assert!(!public_endpoint(ip.parse().unwrap()));
        }
    }
}
