//! User-scoped session metadata. The trial capability must stay out of reports and handoffs.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeTransport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<TrialEndpoint>,
    pub interface: String,
    pub vless: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warp: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_ws: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_fallback: Option<String>,
    pub dpi: u16,
    pub dns: Option<u16>,
    pub dpi_policy: Option<String>,
    pub fast_retry: bool,
}

pub fn dpi_signature(profile: &Value) -> String {
    let mut policy = json!([
        profile["dpiArguments"],
        profile["lists"],
        profile["youtubeStartupRetry"] == true
    ]);
    policy.sort_all_objects();
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&policy).expect("JSON value"))
    )
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialEndpoint {
    pub port: u16,
    pub token: [u8; 32],
    // Older helpers reject unknown request fields.
    #[serde(default)]
    pub supports_tls_timeout: bool,
}

impl std::fmt::Debug for TrialEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrialEndpoint")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialRequest {
    pub url: String,
    pub ip: std::net::Ipv4Addr,
    pub expect: Option<String>,
    /// None is the untreated control on the same physical uplink.
    pub profile: Option<Value>,
    /// Optional TLS handshake budget for the picker and explicit CLI trials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_timeout_secs: Option<u8>,
}

pub const MAX_TRIAL_BYTES: usize = crate::policy::MAX_PROFILE_BYTES + 16 * 1024;

impl TrialEndpoint {
    pub fn measure(&self, request: &TrialRequest) -> Result<Value> {
        let data = serde_json::to_vec(request)?;
        ensure!(data.len() <= MAX_TRIAL_BYTES, "Профиль слишком большой");
        let mut stream = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, self.port).into(),
            Duration::from_secs(3),
        )?;
        stream.set_write_timeout(Some(Duration::from_secs(4)))?;
        stream.set_read_timeout(Some(Duration::from_secs(45)))?;
        stream.write_all(&self.token)?;
        stream.write_all(&(data.len() as u32).to_be_bytes())?;
        stream.write_all(&data)?;
        // Keep the writing half open while waiting. EOF is also the cancellation signal.
        let mut answer = Vec::new();
        stream.take(32 * 1024).read_to_end(&mut answer)?;
        serde_json::from_slice(&answer).context("Сетевой помощник не вернул результат пробы")
    }
}
