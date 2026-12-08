//! Independently published, signed routing profiles. The bundled copy works offline.
use super::{fetch_bytes, release_url, verify_signature, PUBLIC_KEY};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::Path,
};

const LIMIT: u64 = 6_000_000;
const INSTALLED: &str = "recommended-v3.json";
const PENDING: &str = "recommended-pending-v3.json";
pub const MANAGED_PREFIX: &str = "recommended:";

#[derive(Clone, Deserialize, Serialize)]
pub struct Entry {
    pub id: String,
    pub document: Value,
}

impl Entry {
    pub fn key(&self) -> String {
        format!("{MANAGED_PREFIX}{}", self.id)
    }
    pub fn name(&self) -> &str {
        self.document["name"].as_str().unwrap_or_default()
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Catalog {
    pub revision: u64,
    pub profiles: Vec<Entry>,
}

pub fn bundled() -> Catalog {
    macro_rules! entry {
        ($name:literal) => {
            Entry {
                id: $name.into(),
                document: serde_json::from_str(include_str!(concat!(
                    "../../../profiles/",
                    $name,
                    ".json"
                )))
                .expect("bundled profile"),
            }
        };
    }
    Catalog {
        revision: include_str!("../../../profiles/revision")
            .trim()
            .parse()
            .expect("catalog revision"),
        profiles: vec![
            entry!("direct-zapret"),
            entry!("warp-zapret"),
            entry!("blocked"),
            entry!("youtube-3ggl-direct"),
            entry!("discord-vless"),
            entry!("telegram-ws"),
            entry!("all-except-ru-vless"),
            entry!("all-vless"),
        ],
    }
}

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}

fn verified(bytes: &[u8], key: &str) -> Result<Catalog> {
    let envelope: Envelope = serde_json::from_slice(bytes)?;
    verify_signature(
        envelope.payload.as_bytes(),
        envelope.signature.as_bytes(),
        key,
    )?;
    let catalog: Catalog = serde_json::from_str(&envelope.payload)?;
    ensure!(
        catalog.revision > 0 && (1..=16).contains(&catalog.profiles.len()),
        "Некорректный каталог"
    );
    let mut ids = HashSet::new();
    for entry in &catalog.profiles {
        ensure!(
            !entry.id.is_empty()
                && entry.id.len() <= 80
                && entry
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && ids.insert(&entry.id),
            "Некорректный ID профиля"
        );
        ensure!(
            !entry.name().trim().is_empty()
                && entry.name().chars().count() <= 100
                && entry.document["routing"].is_object()
                && entry.document["dns"].is_object()
                && entry.document["lists"].is_object()
                && entry.document["dpiArguments"].is_array()
                && entry.document.to_string().len() <= 1_000_000,
            "Некорректный профиль"
        );
    }
    Ok(catalog)
}

pub fn local(directory: &Path) -> Catalog {
    let base = bundled();
    let file = directory.join(INSTALLED);
    fs::metadata(&file)
        .ok()
        .filter(|m| m.len() <= LIMIT)
        .and_then(|_| fs::read(file).ok())
        .and_then(|data| verified(&data, PUBLIC_KEY).ok())
        .filter(|c| c.revision > base.revision)
        .unwrap_or(base)
}

fn download() -> Result<Option<Vec<u8>>> {
    let url = format!("{}/download/profiles-v3/catalog.json", release_url());
    fetch_bytes(&url, LIMIT, true, None)
}

pub fn check(directory: &Path) -> Result<bool> {
    let Some(data) = download()? else {
        return Ok(false);
    };
    let current = local(directory);
    let revision = current.revision;
    let pending = save_newer(directory, PENDING, current, &data, PUBLIC_KEY)?;
    Ok(pending.revision > revision)
}

pub fn apply_checked(directory: &Path) -> Result<Catalog> {
    let path = directory.join(PENDING);
    let mut data = Vec::new();
    fs::File::open(&path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= LIMIT,
        "Каталог превышает допустимый размер"
    );
    let catalog = save_newer(directory, INSTALLED, local(directory), &data, PUBLIC_KEY)?;
    let _ = fs::remove_file(path);
    Ok(catalog)
}

pub fn refresh(directory: &Path) -> Result<Catalog> {
    let data = download()?.context("Каталог ещё не опубликован")?;
    save_newer(directory, INSTALLED, local(directory), &data, PUBLIC_KEY)
}

fn save_newer(
    directory: &Path,
    name: &str,
    current: Catalog,
    data: &[u8],
    key: &str,
) -> Result<Catalog> {
    let next = verified(data, key).context("Не удалось проверить каталог профилей")?;
    if next.revision <= current.revision {
        return Ok(current);
    }
    fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(directory.join(name))?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn only_a_newer_signed_catalog_replaces_the_offline_copy() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(INSTALLED);
        let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let key = STANDARD.encode(pair.public_key().as_ref());
        let release = |revision| {
            let mut catalog = bundled();
            catalog.revision = revision;
            let payload = serde_json::to_string(&catalog).unwrap();
            serde_json::json!({"signature": STANDARD.encode(pair.sign(payload.as_bytes()).as_ref()), "payload": payload}).to_string()
        };
        let revision = bundled().revision + 1;
        let newer = release(revision);
        let pending =
            save_newer(directory.path(), PENDING, bundled(), newer.as_bytes(), &key).unwrap();
        assert_eq!(pending.revision, revision);
        assert!(!file.exists());
        assert_eq!(local(directory.path()).revision, bundled().revision);
        let staged = fs::read(directory.path().join(PENDING)).unwrap();
        let installed = save_newer(directory.path(), INSTALLED, bundled(), &staged, &key).unwrap();
        assert_eq!(installed.revision, revision);
        let old = release(revision - 1);
        assert_eq!(
            save_newer(
                directory.path(),
                INSTALLED,
                installed.clone(),
                old.as_bytes(),
                &key
            )
            .unwrap()
            .revision,
            revision
        );
        let tampered = newer.replace("zapret", "edited");
        assert!(save_newer(
            directory.path(),
            INSTALLED,
            installed,
            tampered.as_bytes(),
            &key
        )
        .is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), newer);
        fs::write(file, "broken cache").unwrap();
        assert_eq!(local(directory.path()).revision, bundled().revision);
    }
}
