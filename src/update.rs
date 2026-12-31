//! Signed portable upgrades. The game repository token never enters this module.
use super::*;
use semver::Version;
use sha2::{Digest, Sha256};
use std::{io::Read, process::Command, ptr, thread, time::Instant};
use windows_sys::Win32::Security::Cryptography::*;

const RELEASES: &str = "https://github.com/sunih/level-up-rpg-launcher/releases";
const LIMIT: u64 = 32 * 1024 * 1024;
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PUB: &[u8; 64] = include_bytes!("public.key");
static RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Deserialize, Serialize)]
struct Manifest {
    version: String,
    size: u64,
    sha256: String,
    signature: String,
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}
fn check_signature(m: &Manifest) -> Result<Version> {
    let v = Version::parse(&m.version)?;
    ensure!(
        v.pre.is_empty()
            && v.build.is_empty()
            && m.size > 0
            && m.size <= LIMIT
            && m.sha256.len() == 64
            && m.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "Metadatos inválidos."
    );
    ensure!(
        m.signature.len() == 128 && m.signature.is_ascii(),
        "Firma inválida."
    );
    let mut sig = [0u8; 64];
    for (i, x) in sig.iter_mut().enumerate() {
        *x = u8::from_str_radix(&m.signature[2 * i..2 * i + 2], 16)?
    }
    let hash = Sha256::digest(format!("levelup-1|{}|{}|{}", m.version, m.size, m.sha256));
    let mut blob = Vec::from(BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend(32u32.to_le_bytes());
    blob.extend(PUB);
    let mut alg = ptr::null_mut();
    let mut key = ptr::null_mut();
    unsafe {
        ensure!(
            BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_ECDSA_P256_ALGORITHM, ptr::null(), 0) == 0,
            "Windows no pudo verificar la firma."
        );
        let imported = BCryptImportKeyPair(
            alg,
            ptr::null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut key,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        ) == 0;
        let valid = imported
            && BCryptVerifySignature(key, ptr::null(), hash.as_ptr(), 32, sig.as_ptr(), 64, 0) == 0;
        if imported {
            BCryptDestroyKey(key);
        }
        BCryptCloseAlgorithmProvider(alg, 0);
        ensure!(
            valid,
            "Firma de publicación incorrecta. Se mantiene la versión actual."
        );
    }
    Ok(v)
}
fn validate(m: &Manifest, exe: &[u8]) -> Result<()> {
    ensure!(
        exe.len() as u64 == m.size && exe.starts_with(b"MZ") && digest(exe) == m.sha256,
        "La descarga no coincide con la versión firmada."
    );
    Ok(())
}
fn fetch(url: String, limit: u64, seconds: u64) -> Result<Vec<u8>> {
    let response = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("LevelUp-Launcher")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(seconds))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()?
        .get(url)
        .send()
        .map_err(|e| e.without_url())?;
    ensure!(
        response.status().is_success(),
        "GitHub no está disponible ({}).",
        response.status().as_u16()
    );
    ensure!(
        response.content_length().is_none_or(|len| len <= limit),
        "Descarga demasiado grande."
    );
    // The limit comes from the signed manifest or the 4 KiB metadata ceiling.
    let mut bytes = Vec::with_capacity((limit + 1) as usize);
    response.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Descarga demasiado grande.");
    Ok(bytes)
}
fn root(data: &Path) -> Result<PathBuf> {
    pack::ordinary(data)?;
    let dir = pack::safe_path(data, Path::new("actualizacion"))?;
    fs::create_dir_all(&dir)?;
    Ok(dir)
}
fn signed_manifest(dir: &Path) -> Result<Manifest> {
    let info = pack::safe_path(dir, Path::new("update.json"))?;
    ensure!(
        info.metadata()?.len() <= 4096,
        "Metadatos demasiado grandes."
    );
    let m: Manifest = serde_json::from_slice(&fs::read(info)?)?;
    check_signature(&m)?;
    Ok(m)
}

fn allow_release(dir: &Path, sha: &str) -> Result<()> {
    let marker = pack::safe_path(dir, Path::new("fallida"))?;
    if marker.try_exists()? && marker.metadata()?.len() == 64 {
        ensure!(
            !fs::read(marker)?.eq_ignore_ascii_case(sha.as_bytes()),
            "Se conserva la versión anterior. Se esperará a una publicación nueva."
        );
    }
    Ok(())
}

fn pending(dir: &Path) -> Result<(Manifest, Vec<u8>)> {
    let m = signed_manifest(dir)?;
    ensure!(
        Version::parse(&m.version)? > Version::parse(CURRENT)?,
        "Versión no aplicable."
    );
    allow_release(dir, &m.sha256)?;
    let file = pack::safe_path(dir, Path::new("siguiente.bin"))?;
    ensure!(file.metadata()?.len() == m.size, "Descarga incompleta.");
    let bytes = fs::read(file)?;
    validate(&m, &bytes)?;
    Ok((m, bytes))
}
fn poll(data: &Path) -> Result<(String, bool)> {
    let dir = root(data)?;
    // Never stage a second update while the previous helper is retiring its own files.
    for _ in 0..30 {
        if !dir.join("inicio.ok").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    ensure!(
        !dir.join("inicio.ok").exists(),
        "La instalación anterior se está completando."
    );
    if let Ok((m, _)) = pending(&dir) {
        return Ok((
            format!(
                "Versión {} lista. El launcher se reiniciará automáticamente.",
                m.version
            ),
            true,
        ));
    }
    let bytes = fetch(format!("{RELEASES}/latest/download/update.json"), 4096, 12)?;
    let m: Manifest = serde_json::from_slice(&bytes)?;
    let version = check_signature(&m)?;
    if version <= Version::parse(CURRENT)? {
        return Ok((format!("Versión {CURRENT} al día."), false));
    }
    allow_release(&dir, &m.sha256)?;
    let exe = fetch(
        format!("{RELEASES}/download/v{version}/LEVEL-UP-RPG.exe"),
        m.size,
        90,
    )?;
    validate(&m, &exe)?;
    write_atomic(&dir.join("siguiente.bin"), &exe)?;
    if let Err(error) = write_atomic(&dir.join("update.json"), &bytes) {
        discard(&dir, &["siguiente.bin"]);
        return Err(error);
    }
    Ok((
        format!("Versión {version} verificada. El launcher se reiniciará automáticamente."),
        true,
    ))
}
#[tauri::command]
pub async fn check_launcher(app: tauri::AppHandle) -> Result<(String, bool), String> {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return Err("Ya se está comprobando el launcher.".into());
    }
    let data = app.state::<AppState>().data.clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || poll(&data).map_err(|e| e.to_string())).await;
    RUNNING.store(false, Ordering::Release);
    result.map_err(|_| "Comprobación interrumpida.".to_string())?
}
// Preserve recovery data until this exact signed release has displayed its UI.
// Handles a late startup or an interruption between swapping the EXE and inicio.ok.
fn installed_release(dir: &Path, exe: &Path) -> bool {
    let Ok(m) = signed_manifest(dir) else {
        return false;
    };
    m.version == CURRENT
        && exe.metadata().is_ok_and(|meta| meta.len() == m.size)
        && fs::read(exe).is_ok_and(|bytes| validate(&m, &bytes).is_ok())
}

fn finish_install(dir: &Path) {
    // Remove the acknowledgement last, since poll waits for it.
    discard(
        dir,
        &[
            "anterior.bin",
            "siguiente.bin",
            "update.json",
            "fallida",
            "inicio.ok",
        ],
    );
}

#[tauri::command]
pub fn ui_ready(app: tauri::AppHandle) {
    let Ok(dir) = root(&app.state::<AppState>().data) else {
        return;
    };
    let updated =
        std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--actualizado"));
    if !updated {
        if dir.join("anterior.bin").exists()
            && std::env::current_exe().is_ok_and(|exe| installed_release(&dir, &exe))
        {
            finish_install(&dir);
        }
        return;
    }
    if write_atomic(&dir.join("inicio.ok"), CURRENT.as_bytes()).is_err() {
        return;
    }
    thread::spawn(move || {
        // Windows locks the running helper. Once it exits, remove the helper
        // and finish cleanup ourselves if its 60 s acknowledgement timer expired.
        for _ in 0..60 {
            thread::sleep(Duration::from_millis(200));
            discard(&dir, &["auxiliar.exe"]);
            if !dir.join("auxiliar.exe").exists() {
                if dir.join("inicio.ok").exists()
                    && std::env::current_exe().is_ok_and(|exe| installed_release(&dir, &exe))
                {
                    finish_install(&dir);
                }
                break;
            }
        }
    });
}
fn discard(dir: &Path, files: &[&str]) {
    for f in files {
        let _ = fs::remove_file(dir.join(f));
    }
}
fn clean_rollback_copy(dir: &Path, exe: &Path) -> Result<()> {
    // After interruption, the restored executable and backup may be identical.
    // Keep any backup with different contents for manual recovery.
    let previous = pack::safe_path(dir, Path::new("anterior.bin"))?;
    if previous.try_exists()?
        && previous.metadata()?.len() <= LIMIT
        && exe.metadata()?.len() == previous.metadata()?.len()
        && fs::read(exe)? == fs::read(&previous)?
    {
        discard(dir, &["anterior.bin"]);
    }
    Ok(())
}

pub fn prepare(data: &Path, exe: &Path) -> Result<bool> {
    let dir = root(data)?;
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--actualizado")) {
        return Ok(false);
    }
    discard(&dir, &["auxiliar.exe", "inicio.ok"]);
    if dir.join("fallida").exists() {
        let _ = clean_rollback_copy(&dir, exe);
    }
    if !dir.join("update.json").exists() {
        discard(&dir, &["siguiente.bin"]);
        return Ok(false);
    }
    if pending(&dir).is_err() {
        if dir.join("anterior.bin").exists() && installed_release(&dir, exe) {
            return Ok(false);
        }
        discard(&dir, &["siguiente.bin", "update.json"]);
        return Ok(false);
    }
    launch_helper(&dir, exe)?;
    Ok(true)
}

#[tauri::command]
pub fn restart_updated(app: tauri::AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    if state.busy.swap(true, Ordering::AcqRel) {
        return Ok(false);
    }
    let start = (|| -> Result<()> {
        let dir = root(&state.data)?;
        pending(&dir)?;
        launch_helper(&dir, &std::env::current_exe()?)
    })();
    if let Err(err) = start {
        state.busy.store(false, Ordering::Release);
        return Err(err.to_string());
    }
    app.exit(0);
    Ok(true)
}

fn launch_helper(dir: &Path, exe: &Path) -> Result<()> {
    let helper = pack::safe_path(dir, Path::new("auxiliar.exe"))?;
    write_atomic(&helper, &fs::read(exe)?)?;
    Command::new(&helper)
        .arg("--instalar")
        .arg(exe.file_name().context("Ruta no válida")?)
        .current_dir(&dir)
        .spawn()?;
    Ok(())
}

pub fn install() -> Result<()> {
    let helper = std::env::current_exe()?;
    let dir = helper.parent().context("Ruta no válida")?;
    let base = dir
        .parent()
        .and_then(Path::parent)
        .context("Ruta no válida")?;
    ensure!(
        helper == base.join("LevelUp.data/actualizacion/auxiliar.exe"),
        "Actualizador fuera de su carpeta."
    );
    let name = std::env::args_os()
        .nth(2)
        .context("Falta nombre del launcher")?;
    let name = Path::new(&name);
    ensure!(
        name.file_name() == Some(name.as_os_str())
            && name
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe")),
        "Destino inválido."
    );
    let target = pack::safe_path(base, name)?;
    let (m, bytes) = pending(dir)?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(base.join("LevelUp.data/launcher.lock"))?;
    let start = Instant::now();
    while lock.try_lock().is_err() {
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "Cierra el launcher para actualizar."
        );
        thread::sleep(Duration::from_millis(100))
    }
    let old = fs::read(&helper)?;
    ensure!(
        target.metadata()?.len() == old.len() as u64 && fs::read(&target)? == old,
        "El ejecutable original ha cambiado."
    );
    let previous = dir.join("anterior.bin");
    write_atomic(&previous, &old)?;
    // Arm the failure marker before replacement. Even an interrupted rollback
    // cannot relaunch the same failing binary on the next startup.
    write_atomic(&dir.join("fallida"), m.sha256.as_bytes())?;
    discard(dir, &["inicio.ok"]);
    let mut swapped = false;
    for _ in 0..40 {
        if write_atomic(&target, &bytes).is_ok() {
            swapped = true;
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }
    drop(lock);
    if !swapped {
        discard(dir, &["anterior.bin", "siguiente.bin", "update.json"]);
        Command::new(&target).current_dir(base).spawn()?;
        bail!("Windows bloqueó el reemplazo. Se usa la versión anterior.")
    }
    let mut child = Command::new(&target)
        .current_dir(base)
        .arg("--actualizado")
        .spawn()
        .ok();
    let started = Instant::now();
    while let Some(proc) = child.as_mut() {
        if fs::read_to_string(dir.join("inicio.ok")).ok().as_deref() == Some(&m.version) {
            finish_install(dir);
            return Ok(());
        }
        if proc.try_wait()?.is_some() {
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            // The new process is still alive. Keep its recovery files and let
            // ui_ready finish later without a modal dialog locking the helper.
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    ensure!(
        digest(&fs::read(&target)?) == m.sha256,
        "El archivo cambió, se conserva el respaldo."
    );
    write_atomic(&target, &old)?;
    discard(
        dir,
        &["anterior.bin", "siguiente.bin", "update.json", "inicio.ok"],
    );
    Command::new(&target).current_dir(base).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_signed_version_and_rejects_tampering() {
        let mut m=Manifest{version:"2.1.1".into(),size:3,sha256:digest(b"abc"),signature:"4CFCF2FCE45064B595D4D19E6011CA6F7BB69D323170A8EA58BE61F186068275D001D13FCF1F7BFA4DAFD207B52922C61170D992FEECBAB245D673D0B8EC5183".into()};
        assert!(check_signature(&m).is_ok());
        m.version = "2.2.1".into();
        assert!(check_signature(&m).is_err());
        assert!(validate(&m, b"MZx").is_err());
    }
    #[test]
    fn interrupted_rollback_blocks_only_the_failed_release() {
        let d = tempfile::tempdir().unwrap();
        let dir = root(d.path()).unwrap();
        let failed = digest(b"failed");
        assert!(allow_release(&dir, &failed).is_ok());
        fs::write(dir.join("fallida"), failed.as_bytes()).unwrap();
        assert!(allow_release(&dir, &failed.to_ascii_uppercase()).is_err());
        assert!(allow_release(&dir, &digest(b"fixed")).is_ok());
    }

    #[test]
    fn cleanup_only_after_confirmation_and_only_for_update_files() {
        let d = tempfile::tempdir().unwrap();
        let dir = root(d.path()).unwrap();
        for file in [
            "anterior.bin",
            "siguiente.bin",
            "update.json",
            "inicio.ok",
            "fallida",
            "other.bin",
        ] {
            fs::write(dir.join(file), b"sample").unwrap();
        }
        assert!(!installed_release(&dir, &dir.join("other.bin")));
        assert!(dir.join("anterior.bin").exists());
        finish_install(&dir);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(fs::read(dir.join("other.bin")).unwrap(), b"sample");
    }

    #[test]
    fn cleanup_preserves_distinct_recovery_copy() {
        let d = tempfile::tempdir().unwrap();
        let dir = root(d.path()).unwrap();
        let exe = d.path().join("test.exe");
        let old = dir.join("anterior.bin");
        fs::write(&exe, b"exe1").unwrap();
        fs::write(&old, b"exe2").unwrap();
        clean_rollback_copy(&dir, &exe).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"exe2");
        fs::write(&old, b"exe1").unwrap();
        clean_rollback_copy(&dir, &exe).unwrap();
        assert!(!old.exists());
        assert_eq!(fs::read(&exe).unwrap(), b"exe1");
    }

    #[test]
    fn corrupted_download_keeps_current_exe() {
        let d = tempfile::tempdir().unwrap();
        let dir = root(d.path()).unwrap();
        fs::write(dir.join("update.json"), b"{}").unwrap();
        fs::write(dir.join("siguiente.bin"), b"broken").unwrap();
        let exe = d.path().join("test.exe");
        fs::write(&exe, b"actual").unwrap();
        assert!(!prepare(d.path(), &exe).unwrap());
        assert_eq!(fs::read(exe).unwrap(), b"actual");
        assert!(!dir.join("siguiente.bin").exists());
    }
}
