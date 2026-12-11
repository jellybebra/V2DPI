//! An unprivileged Windows management-window update. The service and its client
//! continue to run from Program Files. Only the desktop process uses this cache.
use super::*;

#[cfg(windows)]
#[path = "msi_delta.rs"]
mod msi_delta;

const RECEIPT: &str = "release.json";
const STAGED_EXE: &str = "v2dpi-desktop.exe";

pub enum WindowsPackage {
    Installer { sha256: String },
    Desktop,
}

pub struct InstalledDesktop {
    pub version: String,
    pub executable: PathBuf,
}

fn asset_name(revision: &str) -> String {
    format!("V2DPI-windows-desktop-{revision}.exe")
}

pub fn prepare_windows(
    version: &str,
    revision: Option<&str>,
    stage: &Path,
    stopping: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<WindowsPackage> {
    let release = requested_release(version, Some(stopping))?;
    if let Some(name) = revision
        .map(asset_name)
        .filter(|name| release.assets.contains_key(name))
    {
        if download_asset(
            &release,
            &name,
            &stage.join(STAGED_EXE),
            Some(stopping),
            &mut progress,
        )
        .is_ok()
        {
            fs::write(stage.join(RECEIPT), serde_json::to_vec(&release.receipt)?)?;
            return Ok(WindowsPackage::Desktop);
        }
    }
    #[cfg(windows)]
    if revision.is_some()
        && release
            .assets
            .keys()
            .any(|name| name.starts_with("V2DPI-windows-from-"))
    {
        // Desktop-only updates take precedence. An unavailable baseline, a bad
        // delta or a failed reconstruction leaves the full-MSI path available.
        if let Ok(sha256) = msi_delta::prepare(&release, stage, stopping, &mut progress) {
            return Ok(WindowsPackage::Installer { sha256 });
        }
        ensure!(!stopping.load(Ordering::Acquire), "Загрузка отменена");
    }
    let sha256 = download_asset(
        &release,
        WINDOWS_INSTALLER,
        &stage.join(WINDOWS_INSTALLER),
        Some(stopping),
        progress,
    )?;
    Ok(WindowsPackage::Installer { sha256 })
}

fn desktop_release(
    dir: &Path,
    revision: &str,
    current: &str,
    key: &str,
) -> Result<(Version, Asset, Receipt)> {
    let mut bytes = Vec::new();
    fs::File::open(dir.join(RECEIPT))?
        .take(3 * META_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= 3 * META_LIMIT,
        "Слишком большой манифест"
    );
    let receipt: Receipt = serde_json::from_slice(&bytes)?;
    let mut release = receipt.verify(key)?;
    ensure!(
        release.version > stable(current)?,
        "Эта версия уже установлена или устарела"
    );
    let asset = release
        .assets
        .remove(&asset_name(revision))
        .context("Несовместимая версия интерфейса")?;
    Ok((release.version, asset, release.receipt))
}

fn cached_exe(cache: &Path, asset: &Asset) -> PathBuf {
    cache.join(format!("{}.exe", asset.sha256))
}

fn load(cache: &Path, revision: &str, current: &str, key: &str) -> Result<InstalledDesktop> {
    let (version, asset, _) = desktop_release(cache, revision, current, key)?;
    let executable = cached_exe(cache, &asset);
    verify_file(&mut fs::File::open(&executable)?, &asset, None)?;
    Ok(InstalledDesktop {
        version: version.to_string(),
        executable,
    })
}

pub fn installed(cache: &Path, revision: &str, current: &str) -> Option<InstalledDesktop> {
    load(cache, revision, current, PUBLIC_KEY).ok()
}

pub fn activate(
    stage: &Path,
    cache: &Path,
    revision: &str,
    current: &str,
) -> Result<InstalledDesktop> {
    activate_with_key(stage, cache, revision, current, PUBLIC_KEY)
}

fn activate_with_key(
    stage: &Path,
    cache: &Path,
    revision: &str,
    current: &str,
    key: &str,
) -> Result<InstalledDesktop> {
    let (version, asset, signed) = desktop_release(stage, revision, current, key)?;
    fs::create_dir_all(cache)?;
    let writer = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(cache.join("update.lock"))?;
    writer
        .try_lock()
        .context("Уже устанавливается другое обновление")?;
    if let Ok(existing) = load(cache, revision, current, key) {
        if stable(&existing.version)? >= version {
            return Ok(existing);
        }
    }
    let executable = cached_exe(cache, &asset);
    if fs::File::open(&executable)
        .ok()
        .is_none_or(|mut f| verify_file(&mut f, &asset, None).is_err())
    {
        // TEMP and LocalAppData can live on different volumes.
        let mut file = tempfile::NamedTempFile::new_in(cache)?;
        io::copy(
            &mut fs::File::open(stage.join(STAGED_EXE))?,
            file.as_file_mut(),
        )?;
        verify_file(file.as_file_mut(), &asset, None)?;
        file.as_file().sync_all()?;
        file.persist(&executable)?;
    }
    // Publish the receipt last so an interrupted update leaves the last window usable.
    let mut receipt = tempfile::NamedTempFile::new_in(cache)?;
    serde_json::to_writer(receipt.as_file_mut(), &signed)?;
    receipt.as_file().sync_all()?;
    receipt.persist(cache.join(RECEIPT))?;
    prune_cached_executables(cache, &executable);
    Ok(InstalledDesktop {
        version: version.to_string(),
        executable,
    })
}

fn prune_cached_executables(cache: &Path, executable: &Path) {
    // A previous window can still hold its image open. Retry removal on the next update.
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path != executable
            && path.extension().is_some_and(|ext| ext == "exe")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn only_a_verified_compatible_desktop_supersedes_the_machine_install() {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[3; 32]).unwrap();
        let key = STANDARD.encode(pair.public_key().as_ref());
        let stage = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let sign = |version: &str, data: &[u8]| {
            fs::write(stage.path().join(STAGED_EXE), data).unwrap();
            let hash = file_hash(
                &mut fs::File::open(stage.path().join(STAGED_EXE)).unwrap(),
                None,
            )
            .unwrap();
            let payload = serde_json::json!({"version":version, "assets":{
                (asset_name("host-a")): {"size":data.len(), "sha256":hash}}})
            .to_string();
            let receipt = Receipt {
                signature: STANDARD.encode(pair.sign(payload.as_bytes()).as_ref()),
                payload,
            };
            fs::write(
                stage.path().join(RECEIPT),
                serde_json::to_vec(&receipt).unwrap(),
            )
            .unwrap();
        };
        let apply = || activate_with_key(stage.path(), cache.path(), "host-a", "0.1.42", &key);
        sign("0.1.43", b"first window");
        assert_eq!(apply().unwrap().version, "0.1.43");
        assert!(load(cache.path(), "host-b", "0.1.42", &key).is_err());
        assert!(load(cache.path(), "host-a", "0.1.43", &key).is_err());
        assert!(installed(cache.path(), "host-a", "0.1.42").is_none());
        sign("0.1.44", b"next window");
        fs::write(stage.path().join(STAGED_EXE), b"bad! window").unwrap();
        assert!(apply().is_err());
        assert_eq!(
            load(cache.path(), "host-a", "0.1.42", &key)
                .unwrap()
                .version,
            "0.1.43"
        );
        sign("0.1.44", b"next window");
        let applied = apply().unwrap();
        sign("0.1.43", b"first window");
        assert_eq!(apply().unwrap().version, "0.1.44");
        fs::write(applied.executable, b"bad! window").unwrap();
        assert!(load(cache.path(), "host-a", "0.1.42", &key).is_err());
    }
}
