//! Download signed GitHub release assets. Installation belongs to the native app.
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{digest, signature};
use semver::Version;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PUBLIC_KEY: &str = include_str!("../public-key.txt");
const META_LIMIT: u64 = 16384;
const BUNDLE_LIMIT: u64 = 1024 * 1024 * 1024;
#[derive(Deserialize)]
struct Manifest {
    version: String,
    assets: BTreeMap<String, Asset>,
}
#[derive(Deserialize)]
struct Asset {
    size: u64,
    sha256: String,
}
fn stable(raw: &str) -> Result<Version> {
    let v = Version::parse(raw).context("Некорректный номер версии")?;
    ensure!(
        v.pre.is_empty() && v.build.is_empty(),
        "Ожидалась стабильная версия"
    );
    Ok(v)
}
fn asset_name() -> Result<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => Ok("V2DPI-windows-x64.zip"),
        ("macos", "aarch64") => Ok("V2DPI-macos-aarch64.zip"),
        ("macos", "x86_64") => Ok("V2DPI-macos-x86_64.zip"),
        _ => bail!("Нет обновлений для этой платформы"),
    }
}

fn release_url() -> String {
    let repo = option_env!("V2DPI_RELEASE_REPOSITORY").unwrap_or("jellybebra/V2DPI");
    format!("https://github.com/{repo}/releases")
}
fn system_curl() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join(r"System32\curl.exe")
    } else {
        "/usr/bin/curl".into()
    }
}

// Stream into a bounded sink, even on OS curl versions that cannot enforce a
// limit on chunked responses. The reported HTTP status distinguishes no release
// yet from network failures and expired download redirects.
fn fetch(url: &str, mut sink: impl Write, limit: u64, no_release_ok: bool) -> Result<bool> {
    let mut cmd = Command::new(system_curl());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args([
            "--disable",
            "--globoff",
            "--silent",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "8",
            "--connect-timeout",
            "12",
            "--max-time",
            if limit > META_LIMIT { "600" } else { "30" },
            "--user-agent",
            "V2DPI-updater",
            "--write-out",
            "%{stderr}%{http_code}",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Не удалось запустить системный curl")?;
    let copied = io::copy(&mut child.stdout.take().unwrap().take(limit + 1), &mut sink);
    if !matches!(copied, Ok(n) if n <= limit) {
        let _ = child.kill();
        let _ = child.wait();
        copied?;
        bail!("Файл обновления превышает допустимый размер");
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let status = String::from_utf8_lossy(&out.stderr);
        if no_release_ok && out.status.code() == Some(22) && status == "404" {
            return Ok(false);
        }
        bail!(
            "GitHub не отдал файл обновления (HTTP {status}, curl {})",
            out.status
        );
    }
    Ok(true)
}
fn metadata(url: &str, optional: bool) -> Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    Ok(fetch(url, &mut bytes, META_LIMIT, optional)?.then_some(bytes))
}
fn verify_manifest(data: &[u8], sig: &[u8], key: &str) -> Result<Manifest> {
    let key = STANDARD.decode(key.trim())?;
    let sig = STANDARD.decode(std::str::from_utf8(sig)?.trim())?;
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(data, &sig)
        .map_err(|_| anyhow::anyhow!("Недействительная подпись обновления"))?;
    Ok(serde_json::from_slice(data)?)
}
fn manifest(request: Option<&Version>) -> Result<Option<(Version, Asset)>> {
    let base = release_url();
    let path = request
        .map(|v| format!("download/v{v}"))
        .unwrap_or_else(|| "latest/download".into());
    let Some(raw) = metadata(&format!("{base}/{path}/update.json"), request.is_none())? else {
        return Ok(None);
    };
    let hint: Manifest =
        serde_json::from_slice(&raw).context("Некорректный манифест обновления")?;
    let v = stable(&hint.version)?;
    ensure!(
        request.is_none_or(|expected| expected == &v),
        "Версия релиза не совпадает"
    );
    let sig = metadata(&format!("{base}/download/v{v}/update.json.sig"), false)?.unwrap();
    let mut signed = verify_manifest(&raw, &sig, PUBLIC_KEY)?;
    let asset = signed
        .assets
        .remove(asset_name()?)
        .context("В релизе нет сборки для этой платформы")?;
    ensure!(
        asset.size > 0
            && asset.size <= BUNDLE_LIMIT
            && asset.sha256.len() == 64
            && asset.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "Некорректные параметры файла обновления"
    );
    Ok(Some((v, asset)))
}
fn verify_file(file: &mut fs::File, asset: &Asset) -> Result<()> {
    ensure!(
        file.metadata()?.len() == asset.size,
        "Размер файла обновления не совпадает"
    );
    file.rewind()?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let got = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    ensure!(
        got.eq_ignore_ascii_case(&asset.sha256),
        "Контрольная сумма файла обновления не совпадает"
    );
    Ok(())
}
fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let installed = stable(option_env!("V2DPI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")))?;
    match args.as_slice() {
        [cmd] if cmd == "check" => {
            if let Some((v, _)) = manifest(None)? {
                if v > installed {
                    println!("{v}");
                }
            }
        }
        [cmd, version, dest] if cmd == "download" => {
            let v = stable(version.to_str().context("Некорректная версия")?)?;
            ensure!(v > installed, "Эта версия уже установлена или устарела");
            let (_, asset) = manifest(Some(&v))?.context("Релиз не найден")?;
            let dest = Path::new(dest);
            let parent = dest
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            fetch(
                &format!("{}/download/v{v}/{}", release_url(), asset_name()?),
                tmp.as_file_mut(),
                asset.size,
                false,
            )?;
            verify_file(tmp.as_file_mut(), &asset)?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(dest)?;
        }
        _ => bail!("Usage: v2dpi-update check | download VERSION DESTINATION"),
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };

    #[test]
    fn verifies_the_signature_over_exact_manifest_bytes() {
        let secret = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(secret.as_ref()).unwrap();
        let data = br#"{"version":"0.1.2","assets":{}}"#;
        let encoded = STANDARD.encode(pair.sign(data).as_ref());
        let key = STANDARD.encode(pair.public_key().as_ref());
        assert_eq!(
            verify_manifest(data, encoded.as_bytes(), &key)
                .unwrap()
                .version,
            "0.1.2"
        );
        assert!(
            verify_manifest(&[data.as_slice(), b" "].concat(), encoded.as_bytes(), &key).is_err()
        );
        assert!(verify_manifest(data, encoded.as_bytes(), &STANDARD.encode([0; 32])).is_err());
    }

    #[test]
    fn rejects_modified_payload_of_same_size() {
        let mut f = tempfile::tempfile().unwrap();
        let asset = Asset {
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        f.write_all(b"abc").unwrap();
        verify_file(&mut f, &asset).unwrap();
        f.rewind().unwrap();
        f.write_all(b"abd").unwrap();
        assert!(verify_file(&mut f, &asset).is_err());
    }
}
