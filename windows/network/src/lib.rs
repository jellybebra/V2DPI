#[cfg(windows)]
pub use zapret_core::{YouTubeCommand, YouTubeSnapshot};
mod profile;
pub use v2dpi_profile::probe::ProbeTransport;
pub use v2dpi_profile::wireguard::{proton_info, select_proton, validate as validate_wireguard};
#[cfg(any(windows, test))]
mod uplink;
mod validation;
use v2dpi_profile::vless::parse_link;

#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod stage;
#[cfg(windows)]
mod trial;
#[cfg(windows)]
mod xray;
#[cfg(windows)]
pub use probe::{finder, probe, system_curl};
#[cfg(windows)]
pub use session::{
    check_profile, start_profile, start_route, try_start_route, try_start_with_wireguard, Session,
    SessionError,
};
#[cfg(windows)]
pub use stage::prepare_worker_environment;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum ServerRoute {
    WithoutServer,
    Single(String),
    Priority(Vec<String>),
}
impl ServerRoute {
    pub fn connection_profile(&self, json: &str, built_in: bool) -> Result<String, String> {
        let mut profile = validation::parse(json).map_err(|e| e.to_string())?;
        if built_in && matches!(self, Self::WithoutServer) {
            v2dpi_profile::transport::serverless_builtin(&mut profile["routing"]);
            return Ok(profile.to_string());
        }
        Ok(json.to_owned())
    }

    pub fn parse(&self) -> anyhow::Result<v2dpi_profile::priority::Route> {
        let links = match self {
            Self::WithoutServer => anyhow::bail!("VLESS-сервер не выбран"),
            Self::Single(link) => std::slice::from_ref(link),
            Self::Priority(links) => {
                anyhow::ensure!(
                    links.len() >= 2,
                    "Для автопереключения нужны хотя бы два сервера"
                );
                links.as_slice()
            }
        };
        v2dpi_profile::priority::Route::from_nodes(
            links
                .iter()
                .map(|link| Ok(parse_link(link)?.node))
                .collect::<anyhow::Result<_>>()?,
        )
    }
}

pub fn builtin_profile(name: &str) -> Result<String, String> {
    profile::builtin(std::path::Path::new(name))
        .and_then(|v| Ok(serde_json::to_string_pretty(&v)?))
        .map_err(|e| e.to_string())
}

pub fn validate_profile(json: &str) -> Result<(), String> {
    validation::parse(json)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn uses_exit(json: &str, tag: &str) -> Result<bool, String> {
    #[derive(serde::Deserialize)]
    struct Policy {
        #[serde(rename = "telegramWsFallback")]
        telegram_ws_fallback: Option<String>,
        routing: serde_json::Value,
        dns: serde_json::Value,
    }
    let p: Policy = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(v2dpi_profile::transport::uses(
        &p.routing,
        &p.dns,
        p.telegram_ws_fallback.as_deref(),
        tag,
    ))
}

pub fn server_identity(uri: &str) -> Result<String, String> {
    parse_link(uri)
        .map(|p| p.node.identity())
        .map_err(|e| e.to_string())
}

pub fn server_host(uri: &str) -> Result<String, String> {
    parse_link(uri)
        .map(|p| p.node.host)
        .map_err(|e| e.to_string())
}

pub fn server_endpoint(uri: &str) -> Result<String, String> {
    parse_link(uri)
        .map(|p| p.node.endpoint_label())
        .map_err(|e| e.to_string())
}

pub fn server_label(uri: &str) -> Result<String, String> {
    parse_link(uri).map(|p| p.name).map_err(|e| e.to_string())
}

pub fn validate_server(uri: &str) -> Result<(), String> {
    parse_link(uri).map(|_| ()).map_err(|e| e.to_string())
}

pub use validate_profile as validate_profile_for_storage;
mod subscription;
#[cfg(windows)]
pub use subscription::download_subscription;
pub use subscription::{subscription_host, subscription_url};
