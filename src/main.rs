#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod backups;
mod launch;
mod storage;
mod update;
use std::sync::{mpsc, Mutex};
static MOD_RESPONSE: Mutex<Option<(u64, mpsc::Sender<Option<Vec<String>>>)>> = Mutex::new(None);
#[tauri::command]
fn mod_response(id: u64, keep: Option<Vec<String>>) -> Result<(), String> {
    let mut guard = MOD_RESPONSE.lock().map_err(|_| "Sesión no disponible")?;
    if guard.as_ref().map(|x| x.0) != Some(id) {
        return Err("La revisión ya se cerró.".into());
    }
    guard
        .take()
        .unwrap()
        .1
        .send(keep)
        .map_err(|_| "Revisión caducada.".into())
}
fn ask_mods(app: &tauri::AppHandle, files: Vec<Value>) -> Result<Vec<String>> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    *MOD_RESPONSE.lock().unwrap() = Some((id, tx));
    let result = (|| -> Result<_> {
        app.emit("review-mods", json!({"id":id,"files":files}))?;
        rx.recv_timeout(Duration::from_secs(1800))
            .context("La revisión caducó. No se aplicaron los cambios.")?
            .context("Sincronización cancelada. Se conservaron los mods.")
    })();
    MOD_RESPONSE.lock().unwrap().take();
    result
}

mod pack;
mod portable;
use anyhow::{anyhow, bail, ensure, Context, Result};
use portable::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    root: String,
    kind: String,
    executable: String,
    sk_data_dir: String,
    instance_id: String,
    args: Vec<String>,
    close_on_play: bool,
    verify_pack_on_start: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            root: String::new(),
            kind: "auto".into(),
            executable: String::new(),
            sk_data_dir: String::new(),
            instance_id: String::new(),
            args: vec![],
            close_on_play: true,
            verify_pack_on_start: true,
        }
    }
}

// 2.1.0 wrote autoCheck=false even when the user never touched the switch.
// A distinct key lets existing installations adopt the new default once.
fn check_pack(action: &str, cfg: &Config) -> bool {
    action == "check"
        || (cfg.verify_pack_on_start
            && matches!(action, "status" | "login" | "restore_mod" | "remove_mod"))
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn startup_migrates_old_settings_and_respects_new_opt_out() {
        for raw in [r#"{}"#, r#"{"autoCheck":false}"#, r#"{"autoCheck":true}"#] {
            let mut cfg: Config = serde_json::from_str(raw).unwrap();
            assert!(check_pack("status", &cfg));
            assert!(check_pack("login", &cfg));
            assert!(!check_pack("fallback", &cfg));
            assert!(!check_pack("sync", &cfg));
            cfg.verify_pack_on_start = false;
            let saved = json!(cfg);
            assert_eq!(saved["verifyPackOnStart"], false);
            let restored: Config = serde_json::from_value(saved).unwrap();
            assert!(!check_pack("status", &restored));
            assert!(!check_pack("login", &restored));
            assert!(check_pack("check", &restored));
        }
    }
}

#[derive(Clone)]
struct AppState {
    base: PathBuf,
    data: PathBuf,
    busy: Arc<AtomicBool>,
}
struct Busy(Arc<AtomicBool>);
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release)
    }
}

fn execute(
    app: tauri::AppHandle,
    state: AppState,
    action: String,
    payload: Value,
) -> Result<Value> {
    let log = |level: &str, text: &str| {
        let _ = app.emit("journal", json!({"level":level,"text":text}));
    };
    let a = action.as_str();
    if a == "token_page" {
        token_page()?;
        return Ok(Value::Null);
    }
    if a == "pick" {
        let picker = rfd::FileDialog::new().set_directory(&state.base);
        let path = if payload["file"] == true {
            picker
                .set_title("Selecciona el launcher")
                .add_filter("Launcher de Minecraft", &["exe", "jar"])
                .pick_file()
        } else if payload["skData"] == true {
            picker
                .set_title("Carpeta de datos existente de SKlauncher 3.2")
                .pick_folder()
        } else {
            picker
                .set_title("Elige una instancia de Minecraft o el repositorio")
                .pick_folder()
                .map(select_dir)
        };
        return Ok(json!(path));
    }
    let input = if a == "fallback" {
        Config {
            root: "Instancia".into(),
            ..Config::default()
        }
    } else if matches!(a, "save" | "preview" | "create") {
        serde_json::from_value(payload.clone()).context("Revisa los ajustes del launcher.")?
    } else {
        state.read_cfg()?
    };
    let (mut cfg, mut known, mut root) = state.resolve(input)?;
    let mut instance = pack::instance(&root);
    if cfg.kind == "sk"
        && matches!(
            a,
            "save" | "sync" | "open_mods" | "rebuild" | "remove_mod" | "restore_mod"
        )
    {
        launch::validate_sk_game(&instance)?;
    }
    if matches!(a, "sync" | "play" | "rebuild" | "server") {
        ensure!(
            payload["root"] == cfg.root && payload["instance"] == json!(instance),
            "Cambió la carpeta de la instancia. Verifica los datos antes de continuar."
        );
    }
    match a {
        "preview" => {
            return Ok(
                json!({"known":known,"plan":launch::plan(&state.base,&instance,&cfg).unwrap_or_else(|e|json!({"error":e.to_string()}))}),
            )
        }
        "save" => {
            if cfg.kind == "sk" {
                launch::validate_sk_data(&cfg)?;
            }
            if !cfg.executable.is_empty() {
                let p = Path::new(&cfg.executable);
                ensure!(
                    p.is_file()
                        && matches!(
                            p.extension()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_ascii_lowercase()
                                .as_str(),
                            "exe" | "jar"
                        ),
                    "Elige un .exe o .jar existente."
                );
            }
            ensure!(
                root.is_dir()
                    || root == state.base.join("Instancia")
                    || root
                        .parent()
                        .is_some_and(|d| d.join("instance.cfg").is_file()),
                "La carpeta elegida no existe."
            );
            state.save_cfg(&cfg)?;
            known["suggested"] = json!(false);
            log("ok", "Ajustes guardados.");
        }
        "create" => {
            let path = launch::create_instance(&state.base, &cfg, "21.1.268")?;
            cfg.root = path.to_string_lossy().into_owned();
            cfg.instance_id = String::new();
            cfg.args.clear();
            (cfg, known, root) = state.resolve(cfg)?;
            instance = pack::instance(&root);
            state.save_cfg(&cfg)?;
            log(
                "ok",
                "Instancia LEVEL-UP-RPG creada. Sincronízala para instalar el pack.",
            );
        }
        "storage" | "clean" | "open_mods" | "remove_mod" | "backups" | "restore_mod"
        | "open_backups" => {
            ensure!(
                payload["root"] == cfg.root,
                "La instancia cambió. Actualiza los datos."
            );
            ensure!(
                same_drive(&state.base, &root),
                "La instancia debe estar en la misma unidad."
            );
            ensure!(
                root.exists() || root == state.base.join("Instancia"),
                "La carpeta seleccionada ya no existe."
            );
            pack::ordinary(&root)?;
            pack::ordinary(&instance)?;
            if a == "open_mods" {
                let mods = pack::safe_path(&instance, Path::new("mods"))?;
                fs::create_dir_all(&mods)?;
                open(mods.as_os_str())?;
                return Ok(Value::Null);
            }
            if matches!(a, "backups" | "open_backups" | "restore_mod" | "clean") {
                ensure!(
                    payload["instance"] == json!(instance),
                    "La instancia cambió. Vuelve a abrir esta sección."
                );
            }
            if a == "backups" {
                return backups::list(&instance);
            }
            if a == "open_backups" {
                let folder = pack::safe_path(&instance, Path::new(".levelup-respaldo"))?;
                ensure!(folder.is_dir(), "Aún no hay respaldos en esta instancia.");
                open(folder.as_os_str())?;
                return Ok(Value::Null);
            }
            if a == "restore_mod" {
                backups::restore(&instance, &payload["entry"])?;
                log(
                    "ok",
                    &format!(
                        "Mod restaurado · {}",
                        payload["entry"]["file"].as_str().unwrap_or_default()
                    ),
                );
            } else if a == "remove_mod" {
                ensure!(
                    payload["instance"] == json!(instance),
                    "La instancia cambió."
                );
                pack::remove_mod(
                    &instance,
                    payload["file"].as_str().unwrap_or_default(),
                    &log,
                )?;
            } else {
                return storage::inspect(
                    &instance,
                    if a == "clean" { Some(&payload) } else { None },
                );
            }
        }
        "open" => {
            if !instance.exists() && root == state.base.join("Instancia") {
                fs::create_dir_all(&instance)?;
            }
            ensure!(instance.is_dir(), "La carpeta de juego no existe.");
            open(instance.as_os_str())?;
            return Ok(Value::Null);
        }
        "login" => {
            let token = payload.as_str().unwrap_or_default().trim();
            ensure!(
                !token.is_empty() && token.len() < 1024,
                "Introduce tu token personal de GitHub."
            );
            let name = pack::login(token)?;
            let data = protect(&serde_json::to_vec(&(&name, token))?, false)?;
            write_atomic(&state.data.join("sesion.bin"), &data)?;
            log("ok", "Acceso al repositorio verificado.");
        }
        "logout" => {
            let p = state.data.join("sesion.bin");
            if p.exists() {
                fs::remove_file(p)?;
            }
            log("ok", "Sesión local eliminada.");
        }
        "play" => {
            launch::plan(&state.base, &instance, &cfg)?;
            ensure!(
                instance.is_dir(),
                "Elige una instancia existente o sincroniza el pack antes de jugar."
            );
            if same_drive(&state.base, &root) {
                pack::run("before_play", &root, "", &log)?;
            } else {
                ensure!(
                    !root.join(".git").exists(),
                    "Para preparar este repositorio, coloca el launcher en la misma unidad."
                );
            }
            let message = launch::play(&state.base, &instance, &cfg)?;
            log("ok", &message);
            return Ok(json!({"message":message,"close":cfg.close_on_play}));
        }
        "sync" | "server" | "rebuild" => {
            ensure!(
                same_drive(&state.base, &root),
                "Mantén el launcher y la instancia en la misma unidad para escribir datos."
            );
            ensure!(
                root.exists() || root == state.base.join("Instancia"),
                "La instancia guardada ya no existe. Elige otra carpeta."
            );
            if a == "sync" {
                state.save_cfg(&cfg)?;
                known["suggested"] = json!(false);
            }
        }
        "status" | "check" | "fallback" => {}
        _ => bail!("Acción desconocida."),
    }
    let (user, token) = state.session();
    let op = match a {
        _ if check_pack(a, &cfg) => "check",
        "sync" | "rebuild" | "server" => a,
        _ => "status",
    };
    let mut result = pack::reviewed(op, &root, &token, &log, &|files| ask_mods(&app, files))?;
    if !result.is_object() {
        result = pack::run("status", &root, &token, &log)?;
    }
    result["packChecked"] = json!(op == "check");
    result["githubLoggedIn"] = json!(!token.is_empty());
    result["githubUser"] = json!(user);
    result["config"] = json!(cfg);
    result["known"] = known;
    result["plan"] = launch::plan(&state.base, &instance, &cfg)
        .unwrap_or_else(|e| json!({"error":e.to_string()}));
    result["portable"] = json!(state.base.join("Instancia"));
    Ok(result)
}

#[tauri::command]
async fn request(app: tauri::AppHandle, action: String, payload: Value) -> Result<Value, String> {
    let state = app.state::<AppState>().inner().clone();
    if state.busy.swap(true, Ordering::AcqRel) {
        return Err("Hay una operación en curso.".into());
    }
    let busy = Busy(state.busy.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = busy;
        execute(app, state, action, payload).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|_| "La operación se interrumpió.".to_string())?
}

fn run() -> Result<()> {
    let base = std::env::current_exe()?
        .parent()
        .context("No se encontró la carpeta del ejecutable.")?
        .to_path_buf();
    let data = base.join("LevelUp.data");
    fs::create_dir_all(&data)
        .context("Guarda el launcher en una carpeta con permiso de escritura.")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(data.join("launcher.lock"))?;
    lock.try_lock()
        .map_err(|_| anyhow!("Ya hay una ventana de LEVEL UP+ RPG abierta en esta carpeta."))?;
    if update::prepare(&data, &std::env::current_exe()?).unwrap_or(false) {
        return Ok(());
    }
    let session = tempfile::Builder::new()
        .prefix("vista-")
        .tempdir_in(&data)?;
    for entry in fs::read_dir(&data)?.flatten() {
        let p = entry.path();
        if entry.file_name().to_string_lossy().starts_with("vista-")
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && p.join(".levelup-webview").is_file()
            && p != session.path()
        {
            let _ = fs::remove_dir_all(p);
        }
    }
    fs::write(session.path().join(".levelup-webview"), b"")?;
    let profile = session.path().join("web");
    let tmp = data.join("tmp");
    fs::create_dir_all(&tmp)?;
    std::env::set_var("TEMP", &tmp);
    std::env::set_var("TMP", &tmp);
    std::env::remove_var("WEBVIEW2_USER_DATA_FOLDER");
    let state = AppState {
        base,
        data,
        busy: Arc::new(AtomicBool::new(false)),
    };
    let app=tauri::Builder::default().manage(state)
      .invoke_handler(tauri::generate_handler![request,mod_response,update::check_launcher,update::restart_updated,update::ui_ready])
      .setup(move|app|{
        let (width,height) = app.primary_monitor()?.map(|monitor|{
            let screen=monitor.work_area().size;
            let scale=monitor.scale_factor();
            let height=(screen.height as f64/scale-32.).clamp(586.,838.);
            let width=(screen.width as f64/scale-32.).min(1090.).min(1090.-(838.-height)*0.8).max(870.);
            (width,height)
        }).unwrap_or((1090.,838.));
        let win=WebviewWindowBuilder::new(app,"main",WebviewUrl::App("index.html".into()))
          .title("LEVEL UP+ RPG").inner_size(width,height).min_inner_size(870.,586.)
          .center().decorations(false).shadow(true).resizable(true)
          .disable_drag_drop_handler().devtools(false).browser_accelerator_keys(false)
          .background_color(tauri::webview::Color(22,23,30,255))
          .data_directory(profile)
          .additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI,Translate,AutofillServerCommunication --disable-background-networking --disable-component-update --disable-sync --no-first-run --disk-cache-size=1048576 --media-cache-size=1048576 --renderer-process-limit=1 --js-flags=--optimize-for-size --disable-gpu-shader-disk-cache --disable-gpu --disable-extensions")
          .on_navigation(|u|matches!(u.host_str(),Some("tauri.localhost"|"localhost")) && matches!(u.scheme(),"http"|"https"|"tauri"))
          .build()?;
        let handle=app.handle().clone();
        win.on_window_event(move |event|{
            if let tauri::WindowEvent::CloseRequested{api,..}=event{
                if handle.state::<AppState>().busy.load(Ordering::Acquire) {
                    api.prevent_close();
                    let _=handle.emit("wait-close",());
                }
            }
        });
        Ok(())
      }).build(tauri::generate_context!())?;
    app.run_return(|_, _| {});
    for _ in 0..20 {
        if fs::remove_dir_all(session.path()).is_ok() || !session.path().exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn main() {
    let result =
        if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--instalar")) {
            update::install()
        } else {
            run()
        };
    if let Err(err) = result {
        rfd::MessageDialog::new()
            .set_title("LEVEL UP+ RPG")
            .set_level(rfd::MessageLevel::Error)
            .set_description(format!("{err:#}"))
            .show();
    }
}
