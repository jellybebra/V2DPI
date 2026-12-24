//! Only locally shipped HTTPS strategies may be selected by an override.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, net::Ipv4Addr};

// Stable across reordering of the catalog, and independent of the trial hostname.
pub fn strategy_id(args: &[Value]) -> String {
    let mut hash = Sha256::new();
    for arg in args.iter().skip(2) {
        hash.update(arg.as_str().unwrap_or_default());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())[..16].to_owned()
}

pub fn presets(host: &str, port: u16) -> Result<Vec<Value>> {
    let source = crate::bundled::profile("youtube-3ggl-direct").expect("bundled mixed template");
    let args = source["dpiArguments"].as_array().context("dpiArguments")?;
    let mut variants = Vec::new();
    let mut seen = HashSet::new();
    // Take existing HTTPS processing parameters, then scope each candidate to the
    // requested site. Keep payload files and modifiers together with their strategy.
    for section in args.split(|arg| arg == "--new") {
        let flags: Vec<&str> = section.iter().filter_map(Value::as_str).collect();
        if !flags
            .iter()
            .filter_map(|s| s.strip_prefix("--filter-tcp="))
            .any(|ports| ports.split(',').any(|p| p == "443"))
            || flags
                .iter()
                .any(|s| s.starts_with("--filter-l7=") || *s == "--skip")
        {
            continue;
        }
        let Some(method) = flags.iter().find_map(|s| s.strip_prefix("--dpi-desync=")) else {
            continue;
        };
        let selector = if let Ok(ip) = host.parse::<Ipv4Addr>() {
            format!("--ipset-ip={ip}/32")
        } else {
            format!("--hostlist-domains=^{host}")
        };
        let mut candidate = vec![format!("--filter-tcp={port}"), selector];
        // The shipping template contains simple TCP sections. Do not silently drop
        // new packet-processing flags when future catalog versions add them.
        for flag in flags {
            if flag.starts_with("--filter-")
                || flag.starts_with("--ipcache-")
                || flag.starts_with("--hostlist")
                || flag.starts_with("--ipset")
            {
                continue;
            }
            candidate.push(flag.to_owned());
        }
        if !seen.insert(candidate.clone()) {
            continue;
        }
        let mut doc = source.clone();
        doc["name"] = json!(format!("{} · {method}", variants.len() + 1));
        doc["dpiArguments"] = json!(candidate);
        variants.push(doc);
    }
    ensure!(!variants.is_empty(), "В каталоге нет вариантов для HTTPS");
    Ok(variants)
}
