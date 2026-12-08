//! Download signed GitHub release assets. Installation belongs to the native app.
pub mod catalog;

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{digest, signature};
use semver::Version;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fmt, fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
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
        ("windows", "x86_64") => Ok(WINDOWS_INSTALLER),
        ("macos", "aarch64") => Ok("V2DPI-macos-aarch64.zip"),
        ("macos", "x86_64") => Ok("V2DPI-macos-x86_64.zip"),
        _ => bail!("Нет обновлений для этой платформы"),
    }
}

fn release_url() -> String {
    let repo = option_env!("V2DPI_RELEASE_REPOSITORY").unwrap_or("jellybebra/V2DPI");
    format!("https://github.com/{repo}/releases")
}
#[cfg(windows)]
fn system_curl() -> io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buffer = [0; 32768];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len])).join("curl.exe"))
}
#[cfg(not(windows))]
fn system_curl() -> io::Result<PathBuf> {
    Ok("/usr/bin/curl".into())
}

#[derive(Debug)]
struct CurlFailure {
    code: Option<i32>,
    http: Option<u16>,
    host: Option<String>,
}

impl CurlFailure {
    fn from_report(code: Option<i32>, report: &[u8]) -> Self {
        let report = String::from_utf8_lossy(report);
        let mut lines = report.lines();
        let http = lines
            .next()
            .and_then(|line| line.parse().ok())
            .filter(|n| (100..=599).contains(n));
        // Older system curl versions can report the status but lack urle.host.
        let host = lines
            .next()
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 253
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            })
            .map(str::to_owned);
        Self { code, http, host }
    }

    // macOS curl can return 56 instead of 22 for --fail on HTTP/2.
    // Only classify it as an HTTP error when the server supplied an error status.
    fn http_error(&self) -> Option<u16> {
        self.http
            .filter(|status| matches!(self.code, Some(22 | 56)) && (400..600).contains(status))
    }

    fn transient(&self) -> bool {
        // DNS, connection, TLS handshake, timeout, or interrupted transfer.
        self.http_error().is_none()
            && matches!(
                self.code,
                Some(5..=7 | 16 | 18 | 28 | 35 | 52 | 55 | 56 | 92)
            )
    }
}

impl fmt::Display for CurlFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = self.host.as_deref().unwrap_or("GitHub");
        if let Some(status) = self.http_error() {
            return write!(
                f,
                "Сервер {host} вернул HTTP {status} при загрузке обновления."
            );
        }
        match self.code {
            Some(35) => write!(
                f,
                "Не удалось установить защищённое соединение с {host} (TLS, код curl 35)."
            ),
            Some(28) => write!(f, "Истекло время ожидания загрузки с {host}."),
            Some(5..=7) => write!(f, "Не удалось подключиться к {host}."),
            Some(60) => write!(
                f,
                "Не удалось проверить TLS-сертификат при загрузке с {host}."
            ),
            Some(code) => write!(
                f,
                "Не удалось завершить загрузку с {host} (код curl {code})."
            ),
            None => write!(f, "Загрузка с {host} прервана."),
        }
    }
}

impl std::error::Error for CurlFailure {}

// Stream into a bounded sink, even on OS curl versions that cannot enforce a
// limit on chunked responses. The reported HTTP status distinguishes no release
// yet from network failures and expired download redirects.
fn fetch(
    url: &str,
    mut sink: impl Write,
    limit: u64,
    no_release_ok: bool,
    stopping: Option<&AtomicBool>,
) -> Result<bool> {
    let cancelled = || stopping.is_some_and(|flag| flag.load(Ordering::Acquire));
    ensure!(!cancelled(), "Загрузка отменена");
    let mut cmd = Command::new(system_curl()?);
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
            "%{stderr}%{http_code}\n%{urle.host}",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Не удалось запустить системный curl")?;
    let mut source = child.stdout.take().unwrap().take(limit + 1);
    // The GUI can cancel even while curl is waiting for its first response.
    let copied = if let Some(flag) = stopping {
        thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            let process = &mut child;
            scope.spawn(move || {
                while wait.recv_timeout(Duration::from_millis(80))
                    == Err(mpsc::RecvTimeoutError::Timeout)
                {
                    if flag.load(Ordering::Acquire) {
                        let _ = process.kill();
                        break;
                    }
                }
            });
            let result = io::copy(&mut source, &mut sink);
            drop(done);
            result
        })
    } else {
        io::copy(&mut source, &mut sink)
    };
    drop(source);
    if cancelled() {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Загрузка отменена");
    }
    if !matches!(copied, Ok(n) if n <= limit) {
        let _ = child.kill();
        let _ = child.wait();
        copied?;
        bail!("Файл обновления превышает допустимый размер");
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let failure = CurlFailure::from_report(out.status.code(), &out.stderr);
        if no_release_ok && failure.http_error() == Some(404) {
            return Ok(false);
        }
        return Err(failure.into());
    }
    Ok(true)
}

// Each attempt opens a new connection and starts with an empty buffer or file.
fn retry_transfer<T>(mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    for delay_ms in [250, 750] {
        match attempt() {
            Err(error)
                if error
                    .downcast_ref::<CurlFailure>()
                    .is_some_and(CurlFailure::transient) =>
            {
                thread::sleep(Duration::from_millis(delay_ms));
            }
            result => return result,
        }
    }
    attempt()
}
fn fetch_bytes(
    url: &str,
    limit: u64,
    optional: bool,
    stopping: Option<&AtomicBool>,
) -> Result<Option<Vec<u8>>> {
    retry_transfer(|| {
        let mut bytes = Vec::new();
        Ok(fetch(url, &mut bytes, limit, optional, stopping)?.then_some(bytes))
    })
}
fn verify_signature(data: &[u8], sig: &[u8], key: &str) -> Result<()> {
    let key = STANDARD.decode(key.trim())?;
    let sig = STANDARD.decode(std::str::from_utf8(sig)?.trim())?;
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(data, &sig)
        .map_err(|_| anyhow::anyhow!("Недействительная подпись обновления"))
}
fn verify_manifest(data: &[u8], sig: &[u8], key: &str) -> Result<Manifest> {
    verify_signature(data, sig, key)?;
    Ok(serde_json::from_slice(data)?)
}
fn manifest(
    request: Option<&Version>,
    asset_name: &str,
    stopping: Option<&AtomicBool>,
) -> Result<Option<(Version, Asset)>> {
    let base = release_url();
    let path = request
        .map(|v| format!("download/v{v}"))
        .unwrap_or_else(|| "latest/download".into());
    let Some(raw) = fetch_bytes(
        &format!("{base}/{path}/update.json"),
        META_LIMIT,
        request.is_none(),
        stopping,
    )?
    else {
        return Ok(None);
    };
    let hint: Manifest =
        serde_json::from_slice(&raw).context("Некорректный манифест обновления")?;
    let v = stable(&hint.version)?;
    ensure!(
        request.is_none_or(|expected| expected == &v),
        "Версия релиза не совпадает"
    );
    let sig = fetch_bytes(
        &format!("{base}/download/v{v}/update.json.sig"),
        META_LIMIT,
        false,
        stopping,
    )?
    .unwrap();
    let mut signed = verify_manifest(&raw, &sig, PUBLIC_KEY)?;
    let asset = signed
        .assets
        .remove(asset_name)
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
fn verify_file(file: &mut fs::File, asset: &Asset, stopping: Option<&AtomicBool>) -> Result<()> {
    ensure!(
        file.metadata()?.len() == asset.size,
        "Размер файла обновления не совпадает"
    );
    file.rewind()?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buffer = [0; 65536];
    loop {
        ensure!(
            !stopping.is_some_and(|flag| flag.load(Ordering::Acquire)),
            "Загрузка отменена"
        );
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
fn download_asset(
    v: &Version,
    name: &str,
    dest: &Path,
    stopping: Option<&AtomicBool>,
    mut progress: impl FnMut(u64, u64),
) -> Result<String> {
    let (_, asset) = manifest(Some(v), name, stopping)?.context("Релиз не найден")?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = retry_transfer(|| {
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        progress(0, asset.size);
        let output = DownloadWriter {
            file: tmp.as_file_mut(),
            received: 0,
            total: asset.size,
            progress: &mut progress,
        };
        fetch(
            &format!("{}/download/v{v}/{}", release_url(), name),
            output,
            asset.size,
            false,
            stopping,
        )?;
        Ok(tmp)
    })?;
    verify_file(tmp.as_file_mut(), &asset, stopping)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(dest)?;
    Ok(asset.sha256)
}

// Report whole percentages, including a fresh zero when retrying a partial file.
struct DownloadWriter<'a, W, F> {
    file: W,
    received: u64,
    total: u64,
    progress: &'a mut F,
}

impl<W: Write, F: FnMut(u64, u64)> Write for DownloadWriter<'_, W, F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.file.write(buf)?;
        let previous = self.received;
        self.received += n as u64;
        if self.received <= self.total
            && previous * 100 / self.total != self.received * 100 / self.total
        {
            (self.progress)(self.received, self.total);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub const WINDOWS_INSTALLER: &str = "V2DPI-windows-x64.msi";

fn installed_version() -> Result<Version> {
    stable(option_env!("V2DPI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")))
}

pub fn download_worker(dest: &Path, stopping: Option<&AtomicBool>) -> Result<()> {
    download_asset(
        &installed_version()?,
        WINDOWS_INSTALLER,
        dest,
        stopping,
        |_, _| {},
    )
    .map(|_| ())
}

pub fn available_update(stopping: Option<&AtomicBool>) -> Result<Option<String>> {
    let installed = installed_version()?;
    Ok(manifest(None, asset_name()?, stopping)?
        .and_then(|(v, _)| (v > installed).then(|| v.to_string())))
}

pub fn download_update(
    version: &str,
    dest: &Path,
    stopping: Option<&AtomicBool>,
) -> Result<String> {
    download_update_with_progress(version, dest, stopping, |_, _| {})
}

pub fn download_update_with_progress(
    version: &str,
    dest: &Path,
    stopping: Option<&AtomicBool>,
    progress: impl FnMut(u64, u64),
) -> Result<String> {
    let v = stable(version)?;
    ensure!(
        v > installed_version()?,
        "Эта версия уже установлена или устарела"
    );
    download_asset(&v, asset_name()?, dest, stopping, progress)
}

pub fn run_cli() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd] if cmd == "catalog-bundled" => {
            println!("{}", serde_json::to_string(&catalog::bundled())?);
        }
        [cmd, directory] if cmd == "catalog-check" => {
            println!("{}", catalog::check(Path::new(directory))?);
        }
        [cmd, directory] if cmd == "catalog" || cmd == "catalog-refresh" || cmd == "catalog-apply" => {
            let directory = Path::new(directory);
            let catalog = if cmd == "catalog-apply" {
                catalog::apply_checked(directory)?
            } else if cmd == "catalog-refresh" {
                catalog::refresh(directory)?
            } else {
                catalog::local(directory)
            };
            println!("{}", serde_json::to_string(&catalog)?);
        }
        [cmd] if cmd == "check" => {
            if let Some(v) = available_update(None)? {
                println!("{v}");
            }
        }
        [cmd, version, dest] if cmd == "download" => {
            download_update(version.to_str().context("Некорректная версия")?, Path::new(dest), None)?;
        }
        [cmd, version, dest, flag] if cmd == "download" && flag == "--progress" => {
            download_update_with_progress(version.to_str().context("Некорректная версия")?, Path::new(dest), None,
                |received, total| println!("progress {received} {total}"))?;
        }
        [cmd, dest] if cfg!(windows) && cmd == "download-worker" => {
            download_worker(Path::new(dest), None)?;
        }
        _ => bail!("Usage: v2dpi-update check | download VERSION DESTINATION | download-worker DESTINATION"),
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };

    #[test]
    fn stopping_interrupts_curl_while_waiting_for_a_response() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stopping = AtomicBool::new(false);
        thread::scope(|scope| {
            let worker =
                scope.spawn(|| fetch(&url, Vec::new(), META_LIMIT, false, Some(&stopping)));
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            let _waiting_connection = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    Err(err) => panic!("{err}"),
                }
                assert!(!worker.is_finished() && std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            };
            let interrupted = std::time::Instant::now();
            stopping.store(true, Ordering::Release);
            assert_eq!(
                worker.join().unwrap().unwrap_err().to_string(),
                "Загрузка отменена"
            );
            assert!(interrupted.elapsed() < Duration::from_secs(5));
        });
    }

    #[test]
    fn cancelled_worker_download_leaves_destination_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(WINDOWS_INSTALLER);
        fs::write(&dest, b"existing file").unwrap();
        assert!(download_worker(&dest, Some(&AtomicBool::new(true))).is_err());
        assert_eq!(fs::read(dest).unwrap(), b"existing file");
    }

    #[test]
    fn retries_interrupted_connections_but_preserves_permanent_failures() {
        let mut attempts = 0;
        let recovered = retry_transfer(|| {
            attempts += 1;
            match attempts {
                1 => Err(CurlFailure::from_report(Some(35), b"000\nexample.com").into()),
                2 => Err(CurlFailure::from_report(Some(18), b"200\nexample.com").into()),
                _ => Ok("complete"),
            }
        });
        assert_eq!(recovered.unwrap(), "complete");
        assert_eq!(attempts, 3);

        for (code, report, expected) in [
            (35, "000\nexample.com", 3),
            (28, "000\nexample.com", 3),
            (60, "000\nexample.com", 1),
            (22, "404\nexample.com", 1),
            (56, "404\nexample.com", 1),
            (56, "200\nexample.com", 3),
            (56, "000\nexample.com", 3),
        ] {
            let mut attempts = 0;
            let error = retry_transfer(|| {
                attempts += 1;
                Err::<(), _>(CurlFailure::from_report(Some(code), report.as_bytes()).into())
            })
            .unwrap_err();
            assert_eq!(attempts, expected);
            assert!(error.to_string().contains("example.com"));
            assert_eq!(
                error.to_string().contains("HTTP 404"),
                report.starts_with("404")
            );
        }
        let older_curl = CurlFailure::from_report(
            Some(22),
            b"404\ncurl: unknown --write-out variable: 'urle.host'",
        );
        assert_eq!(older_curl.http, Some(404));
        assert!(older_curl.host.is_none());

        let mut attempts = 0;
        let cancelled = retry_transfer(|| -> Result<()> {
            attempts += 1;
            bail!("Загрузка отменена");
        });
        assert!(cancelled.is_err());
        assert_eq!(attempts, 1);
    }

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
        verify_file(&mut f, &asset, None).unwrap();
        f.rewind().unwrap();
        f.write_all(b"abd").unwrap();
        assert!(verify_file(&mut f, &asset, None).is_err());
    }
}
