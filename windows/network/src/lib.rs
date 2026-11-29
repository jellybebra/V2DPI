mod profile;
mod validation;
mod vless;

#[cfg(windows)]
mod probe;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod stage;
#[cfg(windows)]
mod xray;
#[cfg(windows)]
pub use probe::probe;
#[cfg(windows)]
pub use session::{check_profile, start_profile, Session};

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

pub fn server_identity(uri: &str) -> Result<String, String> {
    vless::xray(uri)
        .map(|v| v.to_string())
        .map_err(|e| e.to_string())
}

pub fn server_label(uri: &str) -> Result<String, String> {
    validate_server(uri)?;
    let parsed = url::Url::parse(uri.trim()).map_err(|_| "Некорректная ссылка VLESS")?;
    let label = percent_encoding::percent_decode_str(parsed.fragment().unwrap_or(""))
        .decode_utf8()
        .map_err(|_| "Некорректное имя сервера")?;
    Ok(if label.trim().is_empty() {
        parsed.host_str().unwrap_or_default()
    } else {
        label.trim()
    }
    .to_owned())
}

pub fn validate_server(link: &str) -> Result<(), String> {
    vless::xray(link).map(|_| ()).map_err(|e| e.to_string())
}

pub fn validate_profile_for_storage(json: &str) -> Result<(), String> {
    validation::parse(json)
        .map(|_| ())
        .map_err(|e| e.to_string())
}
mod subscription;
#[cfg(windows)]
pub use subscription::download_subscription;
pub use subscription::subscription_url;
