//! Detect and start third-party launchers without a shell or account access.
use crate::Config;
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const MMC: &[(&str, &str, &str)] = &[
    ("multimc", "MultiMC", "multimc.cfg"),
    ("ultimmc", "UltimMC", "ultimmc.cfg"),
    ("prism", "PrismLauncher", "prismlauncher.cfg"),
    ("polymc", "PolyMC", "polymc.cfg"),
];

#[derive(Serialize)]
struct Launcher {
    kind: String,
    name: String,
    path: PathBuf,
}

#[derive(Serialize)]
struct Instance {
    name: String,
    path: PathBuf,
    id: String,
    kind: String,
    version: String,
    loader: String,
}

#[derive(Serialize)]
struct Plan {
    program: PathBuf,
    args: Vec<String>,
    name: String,
    direct: bool,
    #[serde(skip)]
    cwd: PathBuf,
}

fn is_mmc(kind: &str) -> bool {
    MMC.iter().any(|x| x.0 == kind)
}

fn kind_from_file(path: &Path) -> &'static str {
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if let Some((kind, _, _)) = MMC.iter().find(|x| stem.eq_ignore_ascii_case(x.1)) {
        return kind;
    }
    if stem.starts_with("sklauncher") {
        "sk"
    } else if matches!(
        stem.as_str(),
        "minecraftlauncher" | "minecraft" | "minecraft launcher"
    ) {
        "official"
    } else {
        "custom"
    }
}

fn launcher(kind: &str, path: PathBuf) -> Launcher {
    let name = match kind {
        "multimc" => "MultiMC",
        "ultimmc" => "UltimMC",
        "prism" => "Prism Launcher",
        "polymc" => "PolyMC",
        "sk" => "SKlauncher",
        "official" => "Minecraft Launcher",
        _ => path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Personalizado"),
    };
    Launcher {
        kind: kind.into(),
        name: name.into(),
        path,
    }
}

fn explicit(base: &Path, config: &Config) -> Option<Launcher> {
    let path = config.executable.trim().trim_matches('"');
    if path.is_empty() {
        return None;
    }
    let path = base.join(path);
    let kind = match config.kind.as_str() {
        "" | "auto" => kind_from_file(&path),
        other => other,
    };
    Some(launcher(kind, path))
}

fn same(a: &Path, b: &Path) -> bool {
    a == b
        || a.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|p| same(p, &path)) {
        paths.push(path);
    }
}

fn volume(base: &Path) -> &Path {
    base.ancestors().last().unwrap_or(base)
}

fn on_drive(base: &Path, path: &Path) -> bool {
    path.is_absolute() && same(volume(base), volume(path))
}

// Only look in known directories on the portable application's drive.
fn locations(base: &Path) -> Vec<PathBuf> {
    let drive = volume(base);
    let mut dirs = vec![base.to_owned()];
    if let Some(parent) = base.parent() {
        push_unique(&mut dirs, parent.to_owned());
    }
    for rel in [
        "",
        "Games",
        "Juegos",
        "Apps",
        "Cache",
        "Program Files",
        "Program Files (x86)",
    ] {
        push_unique(&mut dirs, drive.join(rel));
    }
    for key in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(dir) = env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| on_drive(base, p))
        {
            push_unique(&mut dirs, dir.join("Programs"));
            push_unique(&mut dirs, dir);
        }
    }
    dirs
}

fn candidates(base: &Path, config: &Config, selected: Option<&Path>) -> Vec<Launcher> {
    let mut found = Vec::<Launcher>::new();
    let mut add = |candidate: Launcher| {
        if !found.iter().any(|l| same(&l.path, &candidate.path)) && candidate.path.is_file() {
            found.push(candidate);
        }
    };
    if let Some(chosen) = explicit(base, config) {
        add(chosen);
    }
    let mut dirs = locations(base);
    if let Some(root) = selected
        .and_then(instance_root)
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        if on_drive(base, root) {
            dirs.insert(0, root.to_owned());
        }
    }
    for dir in dirs.into_iter().filter(|p| p.is_dir()) {
        for &(kind, stem, _) in MMC {
            let file = format!("{stem}.exe");
            add(launcher(kind, dir.join(&file)));
            add(launcher(kind, dir.join(stem).join(&file)));
        }
        for file in ["SKlauncher.exe", "SKlauncher.jar"] {
            add(launcher("sk", dir.join(file)));
            add(launcher("sk", dir.join("SKlauncher").join(file)));
        }
        for file in [
            "MinecraftLauncher.exe",
            "Minecraft Launcher/MinecraftLauncher.exe",
            "Microsoft/WindowsApps/Minecraft.exe",
        ] {
            add(launcher("official", dir.join(file)));
        }
    }
    add(launcher(
        "official",
        volume(base).join("XboxGames/Minecraft Launcher/Content/Minecraft.exe"),
    ));
    found
}

fn setting(file: &Path, key: &str) -> Option<String> {
    if fs::metadata(file).ok()?.len() > 1024 * 1024 {
        return None;
    }
    fs::read_to_string(file).ok()?.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        let v = v.trim().trim_matches('"');
        (k.trim() == key && !v.is_empty()).then(|| v.replace("\\\\", "\\"))
    })
}

fn cfg_file(kind: &str, root: &Path) -> PathBuf {
    let name = MMC
        .iter()
        .find(|x| x.0 == kind)
        .map(|x| x.2)
        .unwrap_or("multimc.cfg");
    let file = root.join(name);
    if kind == "ultimmc" && !file.is_file() {
        return root.join("multimc.cfg");
    }
    file
}

fn instances_dir(kind: &str, root: &Path) -> PathBuf {
    root.join(
        setting(&cfg_file(kind, root), "InstanceDir")
            .as_deref()
            .unwrap_or("instances"),
    )
}

fn roots(base: &Path, app: &Launcher) -> Vec<PathBuf> {
    let dir = app.path.parent().unwrap_or(base);
    let mut out = vec![dir.to_owned()];
    if dir
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("bin"))
    {
        if let Some(parent) = dir.parent() {
            push_unique(&mut out, parent.to_owned());
        }
    }
    if matches!(app.kind.as_str(), "prism" | "polymc") && !dir.join("portable.txt").is_file() {
        if let Some(roaming) = env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|p| on_drive(base, p))
        {
            let folder = if app.kind == "prism" {
                "PrismLauncher"
            } else {
                "PolyMC"
            };
            let root = roaming.join(folder);
            if root.is_dir() {
                push_unique(&mut out, root);
            }
        }
    }
    out
}

// The launch argument is the folder ID. The name in instance.cfg is only a label.
fn instance_root(path: &Path) -> Option<&Path> {
    if path.join("instance.cfg").is_file() {
        return Some(path);
    }
    let leaf = path.file_name()?;
    if leaf.eq_ignore_ascii_case(".minecraft") || leaf.eq_ignore_ascii_case("minecraft") {
        return path.parent().filter(|p| p.join("instance.cfg").is_file());
    }
    None
}

fn game_dir(root: &Path, kind: &str) -> PathBuf {
    let dot = root.join(".minecraft");
    let plain = root.join("minecraft");
    if (kind == "prism" && (plain.exists() || !dot.exists())) || (!dot.exists() && plain.exists()) {
        plain
    } else {
        dot
    }
}

fn metadata(root: &Path) -> (String, String) {
    let mut version = String::new();
    let mut loader = String::new();
    let path = root.join("mmc-pack.json");
    if !fs::metadata(&path).is_ok_and(|m| m.len() <= 1024 * 1024) {
        return (version, loader);
    }
    if let Some(pack) = fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        for item in pack["components"].as_array().into_iter().flatten() {
            let v = item["version"]
                .as_str()
                .or_else(|| item["cachedVersion"].as_str())
                .unwrap_or("");
            match item["uid"].as_str().unwrap_or("") {
                "net.minecraft" => version = v.into(),
                "net.neoforged" | "net.neoforged.neoforge" => loader = format!("NeoForge {v}"),
                "net.minecraftforge" => loader = format!("Forge {v}"),
                "net.fabricmc.fabric-loader" => loader = format!("Fabric {v}"),
                "org.quiltmc.quilt-loader" => loader = format!("Quilt {v}"),
                _ => (),
            }
        }
    }
    (version, loader)
}

pub fn discover(base: &Path, config: &Config) -> Value {
    let launchers = candidates(base, config, None);
    let mut instances = Vec::<Instance>::new();
    for app in launchers.iter().filter(|a| is_mmc(&a.kind)) {
        for data in roots(base, app) {
            let dir = instances_dir(&app.kind, &data);
            if !on_drive(base, &dir) {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let root = entry.path();
                let cfg = root.join("instance.cfg");
                if !cfg.is_file() {
                    continue;
                }
                let path = game_dir(&root, &app.kind);
                if instances.iter().any(|i| same(&i.path, &path)) {
                    continue;
                }
                let id = entry.file_name().to_string_lossy().into_owned();
                let name = setting(&cfg, "name").unwrap_or_else(|| id.clone());
                let (version, loader) = metadata(&root);
                instances.push(Instance {
                    name,
                    path,
                    id,
                    kind: app.kind.clone(),
                    version,
                    loader,
                });
            }
        }
    }
    for dir in locations(base) {
        let path = dir.join(".minecraft");
        if path.is_dir() && !instances.iter().any(|i| same(&i.path, &path)) {
            let kind = launchers
                .iter()
                .find(|a| matches!(a.kind.as_str(), "sk" | "official"))
                .map_or("auto", |a| a.kind.as_str());
            instances.push(Instance {
                name: "Minecraft".into(),
                path,
                id: String::new(),
                kind: kind.into(),
                version: String::new(),
                loader: String::new(),
            });
        }
    }
    instances.sort_by_key(|i| {
        (
            i.loader != "NeoForge 21.1.268" || i.version != "1.21.1",
            i.version != "1.21.1",
            i.name.to_lowercase(),
        )
    });
    json!({ "launchers": launchers, "instances": instances })
}

fn options(base: &Path, config: &Config, selected: Option<&Path>) -> Result<Vec<Launcher>> {
    if let Some(app) = explicit(base, config) {
        ensure!(
            app.path.is_file(),
            "No se encontró {}. Vuelve a elegir el launcher en Ajustes.",
            app.path.display()
        );
        return Ok(vec![app]);
    }
    let mut found = candidates(base, config, selected);
    if !matches!(config.kind.as_str(), "auto" | "") {
        found.retain(|app| app.kind == config.kind);
    }
    ensure!(
        !found.is_empty(),
        "Elige el ejecutable .exe o el archivo .jar del launcher en Ajustes."
    );
    Ok(found)
}

fn java(base: &Path, dir: &Path) -> Result<PathBuf> {
    let mut paths = vec![
        dir.join("jre/bin"),
        dir.join("runtime/bin"),
        dir.join("java/bin"),
        base.join("jre/bin"),
        base.join("java/bin"),
    ];
    if let Some(home) = env::var_os("JAVA_HOME")
        .map(PathBuf::from)
        .filter(|p| on_drive(base, p))
    {
        paths.push(home.join("bin"));
    }
    if let Some(path) = env::var_os("PATH") {
        paths.extend(env::split_paths(&path).filter(|p| on_drive(base, p)));
    }
    for dir in paths {
        for name in ["javaw.exe", "java.exe"] {
            let exe = dir.join(name);
            if exe.is_file() {
                return Ok(exe);
            }
        }
    }
    bail!("Para abrir un .jar necesitas Java. Coloca un Java portátil en jre\\bin junto al .jar o elige un launcher .exe.")
}

fn command_plan(base: &Path, instance: &Path, config: &Config) -> Result<Plan> {
    ensure!(
        instance.is_absolute() && instance.is_dir(),
        "Selecciona una carpeta de Minecraft existente."
    );
    let apps = options(base, config, Some(instance))?;
    let root = instance_root(instance);
    let mut linked = None;
    if let Some(parent) = root.and_then(Path::parent) {
        for app in apps.iter().filter(|a| is_mmc(&a.kind)) {
            if let Some(data) = roots(base, app)
                .into_iter()
                .find(|data| same(&instances_dir(&app.kind, data), parent))
            {
                linked = Some((app, data));
                break;
            }
        }
    }
    let explicit_choice =
        !config.executable.is_empty() || !matches!(config.kind.as_str(), "" | "auto");
    let (app, data) = if let Some((app, data)) = linked {
        (app, Some(data))
    } else if explicit_choice {
        (&apps[0], None)
    } else {
        let app = apps.iter().find(|a| matches!(a.kind.as_str(), "sk" | "official"))
            .context("Esta carpeta no está vinculada a una instancia. Selecciona una instancia detectada o configura el launcher y su ruta en Ajustes.")?;
        (app, None)
    };
    let cwd = app
        .path
        .parent()
        .context("Ruta de launcher incompleta.")?
        .to_owned();
    let mut args = Vec::new();
    let ext = app.path.extension().unwrap_or_default();
    let program = if ext.eq_ignore_ascii_case("jar") {
        args.push("-jar".into());
        args.push(app.path.to_string_lossy().into_owned());
        java(base, &cwd)?
    } else {
        ensure!(
            ext.eq_ignore_ascii_case("exe"),
            "Selecciona un archivo .exe o .jar."
        );
        ensure!(
            !env::current_exe().is_ok_and(|p| same(&app.path, &p)),
            "Elige un launcher de Minecraft diferente de esta aplicación."
        );
        app.path.clone()
    };
    let derived = root
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let id = if config.instance_id.trim().is_empty() {
        derived
    } else {
        config.instance_id.trim()
    };
    let mut direct = false;
    if !config.args.is_empty() {
        for arg in &config.args {
            ensure!(
                !arg.contains("{id}") || !id.is_empty(),
                "Introduce el ID de la instancia para usar {{id}}."
            );
            args.push(
                arg.replace("{id}", id)
                    .replace("{instance}", &instance.to_string_lossy()),
            );
        }
    } else if is_mmc(&app.kind) {
        let root = root.context("Selecciona la carpeta minecraft o .minecraft de una instancia que contenga instance.cfg.")?;
        let data = data.context("La instancia no pertenece al launcher elegido. Selecciona una de sus instancias detectadas para jugar con los mods sincronizados.")?;
        ensure!(
            !derived.is_empty() && id.eq_ignore_ascii_case(derived),
            "El ID de esta carpeta es «{derived}». Corrige el ID en Ajustes o déjalo vacío."
        );
        ensure!(same(instance, root) || same(instance, &game_dir(root, &app.kind)),
            "El launcher utiliza otra carpeta. Elige su instancia detectada para sincronizar la ruta correcta.");
        args.extend([
            "--dir".into(),
            data.to_string_lossy().into_owned(),
            "--launch".into(),
            derived.to_owned(),
        ]);
        direct = true;
    } else if matches!(app.kind.as_str(), "sk" | "official") {
        args.extend(["--workDir".into(), instance.to_string_lossy().into_owned()]);
    }
    Ok(Plan {
        program,
        args,
        name: app.name.clone(),
        direct,
        cwd,
    })
}

pub fn plan(base: &Path, instance: &Path, config: &Config) -> Result<Value> {
    Ok(serde_json::to_value(command_plan(base, instance, config)?)?)
}

pub fn play(base: &Path, instance: &Path, config: &Config) -> Result<String> {
    let p = command_plan(base, instance, config)?;
    let mut command = Command::new(&p.program);
    command
        .args(&p.args)
        .current_dir(&p.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW prevents a Java console flash.
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("No se pudo abrir {} ({})", p.name, p.program.display()))?;
    std::thread::sleep(std::time::Duration::from_millis(220));
    if let Some(status) = child.try_wait()? {
        ensure!(
            status.success(),
            "{} se cerró con el código {status}. Comprueba su configuración y la versión de Java.",
            p.name
        );
    }
    if p.direct {
        Ok(format!("Inicio de la instancia solicitado a {}.", p.name))
    } else {
        Ok(format!(
            "Se abrió {}. Si hace falta, selecciona el perfil NeoForge 1.21.1 y pulsa Jugar allí.",
            p.name
        ))
    }
}

/// Create an independent MMC-format instance, only on an explicit user action.
/// Never adopt, overwrite or remove an existing instance or its settings.
pub fn create_instance(base: &Path, config: &Config, neoforge: &str) -> Result<PathBuf> {
    ensure!(
        neoforge.starts_with("21.1.") && neoforge[5..].parse::<u32>().is_ok(),
        "Versión de NeoForge para Minecraft 1.21.1 no válida."
    );
    let app = options(base, config, None)?
        .into_iter()
        .find(|a| is_mmc(&a.kind))
        .context("Para crear una instancia elige MultiMC, UltimMC, Prism Launcher o PolyMC.")?;
    let roots = roots(base, &app);
    let data = roots
        .iter()
        .find(|root| {
            cfg_file(&app.kind, root).is_file()
                || root.join("instances").is_dir()
                || root.join("portable.txt").is_file()
        })
        .or_else(|| roots.first())
        .context("No se encontró la carpeta de datos del launcher.")?;
    let parent = instances_dir(&app.kind, data);
    ensure!(on_drive(base, &parent), "La carpeta de instancias se encuentra en otra unidad. Elige un launcher portátil en la misma unidad.");
    fs::create_dir_all(&parent)
        .with_context(|| format!("No se puede crear la carpeta {}", parent.display()))?;
    let root = parent.join("LEVEL-UP-RPG");
    fs::create_dir(&root).with_context(|| {
        if root.exists() {
            "LEVEL-UP-RPG ya existe. Selecciónala en la lista de instancias.".to_owned()
        } else {
            format!("No se pudo crear {}", root.display())
        }
    })?;
    let game = game_dir(&root, &app.kind);
    let pack = root.join("mmc-pack.json");
    let cfg = root.join("instance.cfg");
    let write_files = || -> Result<()> {
        fs::create_dir(&game)?;
        fs::write(
            &pack,
            serde_json::to_vec_pretty(&json!({
                "formatVersion": 1,
                "components": [
                    {"uid": "net.minecraft", "version": "1.21.1", "important": true, "cachedName": "Minecraft", "cachedVersion": "1.21.1"},
                    {"uid": "net.neoforged", "version": neoforge, "cachedName": "NeoForge", "cachedVersion": neoforge,
                     "cachedRequires": [{"uid": "net.minecraft", "equals": "1.21.1"}]}
                ]
            }))?,
        )?;
        fs::write(
            &cfg,
            b"InstanceType=OneSix\nname=LEVEL UP+ RPG\niconKey=netherstar\nOverrideMemory=false\n",
        )?;
        Ok(())
    };
    if let Err(e) = write_files() {
        let _ = fs::remove_file(&cfg);
        let _ = fs::remove_file(&pack);
        let _ = fs::remove_dir(&game);
        let _ = fs::remove_dir(&root);
        return Err(e.context("No se pudo guardar la instancia nueva."));
    }
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(kind: &str, file: &str) -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir_in(env::current_dir().unwrap()).unwrap();
        let mut config = Config::default();
        config.kind = kind.into();
        let exe = dir.path().join(file);
        fs::write(&exe, b"test fixture, never run").unwrap();
        config.executable = exe.to_string_lossy().into_owned();
        (dir, config)
    }

    #[test]
    fn direct_launch_uses_folder_not_display_name_and_preserves_existing_instances() {
        for &(kind, stem, _) in MMC {
            let (dir, mut config) = fixture(kind, &format!("{stem}.exe"));
            let game = create_instance(dir.path(), &config, "21.1.268").unwrap();
            let root = game.parent().unwrap();
            assert_eq!(
                metadata(root),
                ("1.21.1".into(), "NeoForge 21.1.268".into())
            );
            fs::write(game.join("options.txt"), b"keep").unwrap();
            assert!(create_instance(dir.path(), &config, "21.1.268").is_err());
            assert_eq!(fs::read(game.join("options.txt")).unwrap(), b"keep");
            let p = plan(dir.path(), &game, &config).unwrap();
            assert_eq!(p["direct"], true);
            assert_eq!(
                p["args"],
                json!(["--dir", dir.path(), "--launch", "LEVEL-UP-RPG"])
            );
            config.instance_id = "other".into();
            assert!(plan(dir.path(), &game, &config).is_err());
        }
    }

    #[test]
    fn custom_instance_directory_and_unicode_names() {
        let (dir, config) = fixture("multimc", "MultiMC.exe");
        let root = dir.path().join("Mis juegos").join("Aventura ✦ 2");
        let mc = root.join("minecraft");
        fs::create_dir_all(&mc).unwrap();
        fs::write(dir.path().join("multimc.cfg"), "InstanceDir=Mis juegos\n").unwrap();
        fs::write(root.join("instance.cfg"), "name=Nombre visible\n").unwrap();
        assert_eq!(
            plan(dir.path(), &mc, &config).unwrap()["args"][3],
            "Aventura ✦ 2"
        );
        assert!(plan(dir.path(), dir.path(), &config).is_err());
    }

    #[test]
    fn sklauncher_jar_and_custom_args_are_separate_arguments() {
        let (dir, mut config) = fixture("auto", "SKlauncher.jar");
        let jre = dir.path().join("jre/bin");
        fs::create_dir_all(&jre).unwrap();
        fs::write(jre.join("javaw.exe"), b"fixture").unwrap();
        let mc = dir.path().join("Mi juego & mods");
        fs::create_dir(&mc).unwrap();
        let p = plan(dir.path(), &mc, &config).unwrap();
        assert_eq!(p["direct"], false);
        assert_eq!(
            p["args"],
            json!(["-jar", config.executable, "--workDir", mc])
        );
        config.args = vec!["--id={id}".into(), "{instance}".into()];
        config.instance_id = "Nombre con espacios".into();
        let p = plan(dir.path(), &mc, &config).unwrap();
        assert_eq!(p["args"][2], "--id=Nombre con espacios");
        assert_eq!(p["args"][3], json!(mc));
    }
}

#[cfg(test)]
#[test]
fn sk_and_official_use_the_selected_directory() {
    for (kind, file) in [
        ("official", "MinecraftLauncher.exe"),
        ("sk", "SKlauncher.exe"),
    ] {
        let dir = tempfile::tempdir_in(env::temp_dir()).unwrap();
        let exe = dir.path().join(file);
        fs::write(&exe, b"test fixture").unwrap();
        let mc = dir.path().join("Level Up+ RPG");
        fs::create_dir(&mc).unwrap();
        let cfg = Config {
            kind: kind.to_owned(),
            executable: exe.to_string_lossy().into_owned(),
            ..Config::default()
        };
        let p = plan(dir.path(), &mc, &cfg).unwrap();
        assert_eq!(p["args"], json!(["--workDir", mc]));
        assert_eq!(p["direct"], false)
    }
}
