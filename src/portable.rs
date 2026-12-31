use crate::*;
use std::{ffi::OsStr, io::Write, os::windows::ffi::OsStrExt, path::Component, ptr};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    UI::Shell::ShellExecuteW,
};

pub fn protect(data: &[u8], decrypt: bool) -> Result<Vec<u8>> {
    ensure!(!data.is_empty() && data.len() < 65536, "Sesión no válida.");
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    // DPAPI vincula el secreto al usuario de Windows. Nunca se escribe en texto plano.
    unsafe {
        let ok = if decrypt {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        ensure!(
            ok != 0 && !out.pbData.is_null(),
            "No se pudo acceder a la sesión cifrada de Windows."
        );
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Directorio no válido")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn open(item: &OsStr) -> Result<()> {
    let wide: Vec<u16> = item.encode_wide().chain([0]).collect();
    let code = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            wide.as_ptr(),
            ptr::null(),
            ptr::null(),
            1,
        )
    };
    ensure!(code as isize > 32, "Windows no pudo abrir el destino.");
    Ok(())
}

fn absolute(base: &Path, name: &str) -> Result<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        ensure!(
            matches!(p.components().next(),Some(Component::Prefix(s)) if matches!(s.kind(),std::path::Prefix::Disk(_))),
            "Elige una ruta de disco local."
        );
        return Ok(p.to_owned());
    }
    ensure!(
        p.components().all(|v| matches!(v, Component::Normal(_))),
        "La ruta relativa no es válida."
    );
    Ok(base.join(p))
}

pub fn same_drive(base: &Path, p: &Path) -> bool {
    base.components().next() == p.components().next()
}
pub fn select_dir(p: PathBuf) -> PathBuf {
    if p.join("instance.cfg").is_file() {
        for child in [".minecraft", "minecraft"] {
            if p.join(child).is_dir() {
                return p.join(child);
            }
        }
        return p.join(".minecraft");
    }
    p
}

impl AppState {
    pub fn read_cfg(&self) -> Result<Config> {
        let p = self.data.join("ajustes.json");
        if !p.exists() {
            return Ok(Config::default());
        }
        serde_json::from_slice(&fs::read(p)?)
            .context("No se han podido leer los ajustes portátiles.")
    }
    pub fn save_cfg(&self, c: &Config) -> Result<()> {
        let mut copy = c.clone();
        for s in [&mut copy.root, &mut copy.executable, &mut copy.sk_data_dir] {
            if !s.is_empty() {
                if let Ok(rel) = Path::new(s).strip_prefix(&self.base) {
                    if !rel.as_os_str().is_empty() {
                        *s = rel.to_string_lossy().into_owned();
                    }
                }
            }
        }
        write_atomic(
            &self.data.join("ajustes.json"),
            &serde_json::to_vec_pretty(&copy)?,
        )
    }
    pub fn session(&self) -> (String, String) {
        fs::read(self.data.join("sesion.bin"))
            .ok()
            .and_then(|v| protect(&v, true).ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default()
    }
    pub fn resolve(&self, mut cfg: Config) -> Result<(Config, Value, PathBuf)> {
        cfg.executable = cfg.executable.trim().trim_matches('"').to_string();
        if !cfg.executable.is_empty() {
            cfg.executable = absolute(&self.base, &cfg.executable)?
                .to_string_lossy()
                .into_owned();
        }
        cfg.sk_data_dir = cfg.sk_data_dir.trim().trim_matches('"').to_owned();
        if !cfg.sk_data_dir.is_empty() {
            cfg.sk_data_dir = absolute(&self.base, &cfg.sk_data_dir)?
                .to_string_lossy()
                .into_owned();
        }
        let mut known = launch::discover(&self.base, &cfg);
        cfg.root = cfg.root.trim().trim_matches('"').to_string();
        let mut suggested = false;
        let root = if !cfg.root.is_empty() {
            select_dir(absolute(&self.base, &cfg.root)?)
        } else if self.base.join("mods").is_dir()
            || self.base.join("kubejs").is_dir()
            || (self.base.join(".git").exists() && self.base.join("cliente").is_dir())
        {
            self.base.clone()
        } else {
            let portable = self.base.join("Instancia");
            let suitable = known["instances"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|inst| {
                    inst["version"] == "1.21.1"
                        && inst["loader"]
                            .as_str()
                            .unwrap_or("")
                            .eq_ignore_ascii_case("NeoForge 21.1.268")
                })
                .filter_map(|v| v["path"].as_str())
                .collect::<Vec<_>>();
            if !portable.exists() && suitable.len() == 1 {
                suggested = true;
                PathBuf::from(suitable[0])
            } else {
                portable
            }
        };
        ensure!(
            root.parent().is_some() && !root.starts_with(&self.data),
            "Selecciona una carpeta de juego válida."
        );
        ensure!(
            root.components()
                .all(|x| !matches!(x, Component::ParentDir)),
            "La carpeta no puede incluir segmentos «..»."
        );
        if root.exists() {
            ensure!(root.is_dir(), "Selecciona una carpeta, no un archivo.")
        }
        cfg.root = root.to_string_lossy().into_owned();
        known["suggested"] = Value::Bool(suggested);
        Ok((cfg, known, root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dpapi_session_roundtrip() {
        let v = b"solo-una-prueba";
        let enc = protect(v, false).unwrap();
        assert_ne!(v.as_slice(), enc);
        assert_eq!(protect(&enc, true).unwrap(), v);
    }
    #[test]
    fn paths_are_relative_and_safe() {
        let p = Path::new(r"S:\Launcher");
        assert_eq!(absolute(p, "Instancia").unwrap(), p.join("Instancia"));
        assert!(absolute(p, r"..\otro").is_err());
        assert!(absolute(p, r"\\equipo\otra").is_err());
    }
}

const TOKEN_URL: &str =
    "https://github.com/settings/tokens/new?description=LEVEL-UP-RPG-Launcher&scopes=repo";

// La activación WinRT delega la URL al gestor de protocolos de Windows, sin
// iniciar navegadores por nombre ni pasar directorios de datos de la aplicación.
fn with_token_uri<T>(f: impl FnOnce(&windows::Foundation::Uri) -> Result<T>) -> Result<T> {
    use windows::{
        core::HSTRING,
        Foundation::Uri,
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    };
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    let _runtime = Runtime;
    let uri = Uri::CreateUri(&HSTRING::from(TOKEN_URL))?;
    f(&uri)
}
// Pide al escritorio de la sesión interactiva que abra el único enlace
// permitido. Así el navegador hereda el entorno de Explorer aunque el
// launcher se ejecute desde una herramienta con un perfil temporal.
fn desktop_github() -> Result<()> {
    use windows::{
        core::{Interface, BSTR},
        Win32::{
            System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider,
                    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
                },
                Variant::VARIANT,
            },
            UI::Shell::{
                IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
                SID_STopLevelBrowser, ShellWindows, SVGIO_BACKGROUND, SWC_DESKTOP,
                SWFO_NEEDDISPATCH,
            },
        },
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        struct ComGuard;
        impl Drop for ComGuard {
            fn drop(&mut self) {
                unsafe { CoUninitialize() }
            }
        }
        let _guard = ComGuard;
        let desktops: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let empty = VARIANT::default();
        let mut hwnd = 0;
        let desktop =
            desktops.FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let service: IServiceProvider = desktop.cast()?;
        let shell: IShellBrowser = service.QueryService(&SID_STopLevelBrowser)?;
        let view = shell.QueryActiveShellView()?;
        let background: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let folder: IShellFolderViewDual = background.cast()?;
        let app: IShellDispatch2 = folder.Application()?.cast()?;
        app.ShellExecute(&BSTR::from(TOKEN_URL), &empty, &empty, &empty, &empty)?;
    }
    Ok(())
}
pub fn token_page() -> Result<()> {
    let handoff = std::thread::Builder::new()
        .name("enlace-windows".into())
        .spawn(desktop_github)?
        .join()
        .map_err(|_| anyhow!("Windows no pudo abrir GitHub."))?;
    if handoff.is_ok() {
        return Ok(());
    }
    with_token_uri(|uri| {
        let opened = windows::System::Launcher::LaunchUriAsync(uri)?.join()?;
        ensure!(
            opened,
            "Windows no pudo abrir el enlace. Revisa el navegador predeterminado para HTTPS."
        );
        Ok(())
    })
}
#[cfg(test)]
#[test]
fn windows_resolves_github_link() {
    with_token_uri(|uri| {
        assert_eq!(uri.SchemeName()?.to_string(), "https");
        assert_eq!(uri.Host()?.to_string(), "github.com");
        assert_eq!(uri.AbsoluteUri()?.to_string(), TOKEN_URL);
        Ok(())
    })
    .unwrap()
}

#[cfg(test)]
#[test]
#[ignore = "Abre GitHub en el navegador predeterminado de Windows"]
fn open_github_in_windows() {
    desktop_github().unwrap()
}
#[cfg(test)]
#[test]
fn saves_portable_relative_paths() {
    let t = tempfile::tempdir_in(std::env::temp_dir()).unwrap();
    let base = t.path().to_path_buf();
    let state = AppState {
        data: base.clone(),
        base: base.clone(),
        busy: Arc::new(AtomicBool::new(false)),
    };
    let mut cfg = Config::default();
    cfg.root = base.join("Instancia").to_string_lossy().into_owned();
    cfg.executable = base.join("SKlauncher.jar").to_string_lossy().into_owned();
    cfg.sk_data_dir = base.join("SK Datos").to_string_lossy().into_owned();
    state.save_cfg(&cfg).unwrap();
    let loaded = state.read_cfg().unwrap();
    assert_eq!(loaded.root, "Instancia");
    assert_eq!(loaded.executable, "SKlauncher.jar");
    assert_eq!(loaded.sk_data_dir, "SK Datos");
}
