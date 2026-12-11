use super::*;
use std::ffi::{OsStr, OsString};
use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    fs::OpenOptionsExt,
};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    ApplyDeltaW, MsiEnumRelatedProductsW, MsiGetProductInfoW, INSTALLPROPERTY_LOCALPACKAGE,
};

// Stable WiX UpgradeCode from windows/build-msi.mjs. Each major upgrade has its own ProductCode.
const UPGRADE_CODE: *const u16 = windows_sys::core::w!("{BC61E2DC-50E8-4D9C-93C0-E0C5FD24FDA7}");

fn cached_package() -> Result<PathBuf> {
    let mut product = [0; 39];
    let mut value = vec![0; 32768];
    let mut len = value.len() as u32;
    unsafe {
        ensure!(
            MsiEnumRelatedProductsW(UPGRADE_CODE, 0, 0, product.as_mut_ptr()) == 0,
            "Нет установленного MSI"
        );
        ensure!(
            MsiGetProductInfoW(
                product.as_ptr(),
                INSTALLPROPERTY_LOCALPACKAGE,
                value.as_mut_ptr(),
                &mut len
            ) == 0,
            "Нет MSI в кэше Windows Installer"
        );
    }
    Ok(OsString::from_wide(&value[..len as usize]).into())
}

fn locked(path: &Path) -> io::Result<fs::File> {
    fs::File::options()
        .read(true)
        .share_mode(1 /* FILE_SHARE_READ */)
        .open(path)
}

fn wide(path: &OsStr) -> Vec<u16> {
    path.encode_wide().chain(Some(0)).collect()
}

fn restore(
    base: &Path,
    delta: &Path,
    output: &Path,
    expected: &Asset,
    stopping: &AtomicBool,
) -> Result<()> {
    let base = wide(base.as_os_str());
    let delta = wide(delta.as_os_str());
    let target = wide(output.as_os_str());
    if unsafe { ApplyDeltaW(0, base.as_ptr(), delta.as_ptr(), target.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    verify_file(&mut locked(output)?, expected, Some(stopping))
}

pub(super) fn prepare(
    release: &Release,
    stage: &Path,
    stopping: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<String> {
    prepare_from(
        &cached_package()?,
        &release.assets,
        stage,
        stopping,
        |name, path| download_asset(release, name, path, Some(stopping), &mut progress).map(|_| ()),
    )
}

fn prepare_from(
    base: &Path,
    assets: &BTreeMap<String, Asset>,
    stage: &Path,
    stopping: &AtomicBool,
    download: impl FnOnce(&str, &Path) -> Result<()>,
) -> Result<String> {
    let mut source = locked(base)?;
    ensure!(
        source.metadata()?.len() <= BUNDLE_LIMIT,
        "Слишком большой исходный MSI"
    );
    let hash = file_hash(&mut source, Some(stopping))?;
    let name = format!("V2DPI-windows-from-{hash}.delta");
    let delta = assets.get(&name).context("Нет дельты для этого MSI")?;
    let full = assets.get(WINDOWS_INSTALLER).context("Нет полного MSI")?;
    ensure!(delta.size < full.size, "Полный MSI меньше дельты");
    let temp = tempfile::tempdir_in(stage)?;
    let patch = temp.path().join("update.delta");
    download(&name, &patch)?;
    let mut patch_file = locked(&patch)?;
    verify_file(&mut patch_file, delta, Some(stopping))?;
    let rebuilt = temp.path().join(WINDOWS_INSTALLER);
    restore(base, &patch, &rebuilt, full, stopping)?;
    fs::rename(rebuilt, stage.join(WINDOWS_INSTALLER))?;
    Ok(full.sha256.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(bytes: &[u8]) -> Asset {
        Asset {
            size: bytes.len() as u64,
            sha256: digest::digest(&digest::SHA256, bytes)
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        }
    }

    #[test]
    fn stage_only_the_exact_authenticated_msi() -> Result<()> {
        // Generated with CreateDeltaW for 4096 asterisks, changing byte 99 to 40.
        let patch = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            "UEEzMCeJRk9eid0BGAMCAAgCQIQAARGxg7aADgBIeQ==",
        )?;
        let dir = tempfile::tempdir()?;
        let stage = tempfile::tempdir()?;
        let base = dir.path().join("base.msi");
        let before = vec![42; 4096];
        let mut after = before.clone();
        after[99] = 40;
        fs::write(&base, &before)?;
        let key = format!("V2DPI-windows-from-{}.delta", asset(&before).sha256);
        let mut assets = BTreeMap::from([
            (key.clone(), asset(&patch)),
            (WINDOWS_INSTALLER.into(), asset(&after)),
        ]);
        let stopping = AtomicBool::new(false);
        let prepare = |assets: &BTreeMap<_, _>, bytes: &[u8]| {
            prepare_from(&base, assets, stage.path(), &stopping, |name, path| {
                assert_eq!(name, key);
                Ok(fs::write(path, bytes)?)
            })
        };
        assert!(prepare(&assets, b"damaged download").is_err());
        assets.insert(WINDOWS_INSTALLER.into(), asset(&before));
        assert!(prepare(&assets, &patch).is_err());
        assert_eq!(fs::read_dir(stage.path())?.count(), 0);
        assets.insert(WINDOWS_INSTALLER.into(), asset(&after));
        prepare(&assets, &patch)?;
        assert_eq!(fs::read(stage.path().join(WINDOWS_INSTALLER))?, after);
        fs::write(&base, b"unsupported previous MSI")?;
        assert!(
            prepare_from(&base, &assets, stage.path(), &stopping, |_, _| {
                panic!("downloaded delta for an unsupported MSI")
            })
            .is_err()
        );
        Ok(())
    }
}
