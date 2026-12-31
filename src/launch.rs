//! Detect and start third-party launchers without a shell or account access.
use crate::Config;
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    env, fs,
    path::{Component, Path, PathBuf},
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
    kind: String,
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
        "sk" => path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| s.to_ascii_lowercase().starts_with("sklauncher-"))
            .unwrap_or("SKlauncher"),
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

// Accept the versioned filenames used for portable SKlauncher downloads.
// Only inspect the dedicated SKlauncher folder, never arbitrary downloads.
fn versioned_sk(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    fs::read_dir(dir)
        .ok()?
        .take(256)
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
            let version = stem.strip_prefix("sklauncher-")?;
            let version = version.strip_prefix('v').unwrap_or(version);
            if version.len() > 32 || !version.contains('.') {
                return None;
            }
            let numbers = version
                .split('.')
                .map(|s| {
                    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    s.parse::<u32>().ok()
                })
                .collect::<Option<Vec<_>>>()?;
            let extension = path.extension()?;
            let exe = extension.eq_ignore_ascii_case("exe");
            if (!exe && !extension.eq_ignore_ascii_case("jar"))
                || !entry.file_type().ok()?.is_file()
            {
                return None;
            }
            Some((numbers, exe, path))
        })
        .max()
        .map(|(_, _, path)| path)
}

fn candidates(base: &Path, config: &Config, selected: Option<&Path>) -> Vec<Launcher> {
    let mut found = Vec::<Launcher>::new();
    let mut add = |kind: &str, path: PathBuf| {
        if path.is_file() && !found.iter().any(|l| same(&l.path, &path)) {
            found.push(launcher(kind, path));
        }
    };
    if let Some(chosen) = explicit(base, config) {
        add(&chosen.kind, chosen.path);
    }
    let mut dirs = locations(base);
    if let Some(root) = selected
        .and_then(instance_root)
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        if on_drive(base, root) {
            dirs.retain(|dir| !same(dir, root));
            dirs.insert(0, root.to_owned());
        }
    }
    for dir in dirs.into_iter().filter(|p| p.is_dir()) {
        let has_instances = dir.join("instances").is_dir();
        for &(kind, stem, _) in MMC {
            let file = format!("{stem}.exe");
            add(kind, dir.join(&file));
            let folder = dir.join(stem);
            if folder.is_dir() {
                add(kind, folder.join(&file));
                add(kind, folder.join("bin").join(&file));
            }
            if dir
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(stem))
                || has_instances
            {
                add(kind, dir.join("bin").join(&file));
            }
        }
        let sk = dir.join("SKlauncher");
        for file in ["SKlauncher.exe", "SKlauncher.jar"] {
            add("sk", dir.join(file));
            add("sk", sk.join(file));
        }
        if let Some(path) = versioned_sk(&sk) {
            add("sk", path);
        }
        for file in [
            "MinecraftLauncher.exe",
            "Minecraft Launcher/MinecraftLauncher.exe",
            "Microsoft/WindowsApps/Minecraft.exe",
        ] {
            add("official", dir.join(file));
        }
    }
    add(
        "official",
        volume(base).join("XboxGames/Minecraft Launcher/Content/Minecraft.exe"),
    );
    found
}

fn setting(file: &Path, key: &str) -> Option<String> {
    if fs::metadata(file).ok()?.len() > 1024 * 1024 {
        return None;
    }
    fs::read_to_string(file).ok()?.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        let v = v.trim().trim_matches('"');
        (k.trim_start_matches('\u{feff}')
            .trim()
            .eq_ignore_ascii_case(key)
            && !v.is_empty())
        .then(|| v.replace("\\\\", "\\"))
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
    let path = root.join(
        setting(&cfg_file(kind, root), "InstanceDir")
            .as_deref()
            .unwrap_or("instances"),
    );
    // Windows resolves these segments before opening a normal DOS path.
    // Pass a stable path to both the chooser and the launch plan.
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            part => clean.push(part.as_os_str()),
        }
    }
    clean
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
    if matches!(app.kind.as_str(), "prism" | "polymc")
        && !out
            .iter()
            .any(|folder| folder.join("portable.txt").is_file())
    {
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
    if let Some(pack) = fs::read(path).ok().and_then(|b| {
        serde_json::from_slice::<Value>(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)).ok()
    }) {
        for item in pack["components"].as_array().into_iter().flatten() {
            let v = item["version"]
                .as_str()
                .filter(|v| !v.is_empty())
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

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

// SKlauncher 4 keeps its library separate from the 3.x data directory.
// Only offer folders that look like actual game directories, without opening account files.
fn sk_instances(
    base: &Path,
    config: &Config,
    locations: &[PathBuf],
    seen: &mut HashSet<String>,
    instances: &mut Vec<Instance>,
) {
    let mut libraries = Vec::new();
    for dir in locations {
        for rel in [".sklauncher", "SKlauncher"] {
            push_unique(&mut libraries, dir.join(rel).join("instances"));
        }
    }
    if config.kind == "sk" && !config.root.is_empty() {
        let selected = base.join(&config.root);
        if let Some(parent) = selected.ancestors().take(3).find(|p| {
            p.file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("instances"))
        }) {
            if on_drive(base, parent) && !parent.components().any(|c| c == Component::ParentDir) {
                push_unique(&mut libraries, parent.to_owned());
            }
        }
    }
    for dir in libraries {
        if !dir.is_dir() || crate::pack::ordinary(&dir).is_err() {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.take(512).flatten() {
            let folder = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir())
                || crate::pack::ordinary(&folder).is_err()
                || folder.join("instance.cfg").is_file()
            {
                continue;
            }
            let candidates = [
                folder.join(".minecraft"),
                folder.join("minecraft"),
                folder.clone(),
            ];
            let Some(game) = candidates.into_iter().find(|p| {
                crate::pack::ordinary(p).is_ok()
                    && (p.join("mods").is_dir()
                        || p.join("options.txt").is_file()
                        || p.join("saves").is_dir())
            }) else {
                continue;
            };
            if !seen.insert(path_key(&game)) {
                continue;
            }
            let selected = base.join(&config.root);
            let game = if !config.root.is_empty() && same(&selected, &game) {
                selected
            } else {
                game
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            instances.push(Instance {
                name,
                path: game,
                id: String::new(),
                kind: "sk".into(),
                version: String::new(),
                loader: String::new(),
            });
        }
    }
}

pub fn discover(base: &Path, config: &Config) -> Value {
    let configured = base.join(config.root.trim().trim_matches('"'));
    let selected = (!config.root.is_empty()
        && on_drive(base, &configured)
        && !configured.components().any(|c| c == Component::ParentDir))
    .then_some(configured.as_path());
    let launchers = candidates(base, config, selected);
    let mut instances = Vec::<Instance>::new();
    let mut scanned = HashSet::new();
    let mut seen = HashSet::new();
    for app in launchers.iter().filter(|a| is_mmc(&a.kind)) {
        for data in roots(base, app) {
            let dir = instances_dir(&app.kind, &data);
            if !on_drive(base, &dir) || !scanned.insert(path_key(&dir)) {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                    continue;
                }
                let root = entry.path();
                let cfg = root.join("instance.cfg");
                if !cfg.is_file() {
                    continue;
                }
                let path = game_dir(&root, &app.kind);
                if !seen.insert(path_key(&path)) {
                    continue;
                }
                // JavaScript compares the selected path as a string. Preserve
                // its spelling when InstanceDir was normalized on Windows.
                let path = selected
                    .filter(|p| same(p, &path))
                    .map(Path::to_owned)
                    .unwrap_or(path);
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
    let places = locations(base);
    sk_instances(base, config, &places, &mut seen, &mut instances);
    for dir in places {
        let path = dir.join(".minecraft");
        if path.is_dir() && seen.insert(path_key(&path)) {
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
    instances.sort_by_cached_key(|i| {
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
    // A selected portable instance usually identifies its launcher directly.
    // Avoid scanning every candidate location again for preview and play.
    if let Some(parent) = selected.and_then(instance_root).and_then(Path::parent) {
        if let Some(data) = parent.parent().filter(|p| on_drive(base, p)) {
            for &(kind, stem, _) in MMC {
                if !matches!(config.kind.as_str(), "" | "auto") && config.kind != kind {
                    continue;
                }
                let file = format!("{stem}.exe");
                for path in [data.join(&file), data.join("bin").join(&file)] {
                    if path.is_file() && same(&instances_dir(kind, data), parent) {
                        return Ok(vec![launcher(kind, path)]);
                    }
                }
            }
        }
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
        base.join("runtime/bin"),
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

pub fn validate_sk_game(root: &Path) -> Result<()> {
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    ensure!(
        !name.eq_ignore_ascii_case("mods"),
        "Elige la carpeta de juego que contiene mods. Has seleccionado la propia carpeta mods."
    );
    ensure!(
        !name.eq_ignore_ascii_case("instances") && !name.eq_ignore_ascii_case(".sklauncher"),
        "Elige una instancia concreta de la biblioteca de SKlauncher."
    );
    if !root.join("mods").is_dir() {
        for child in [".minecraft", "minecraft"] {
            let game = root.join(child);
            ensure!(
                !game.join("mods").is_dir(),
                "Selecciona la carpeta de juego {} en Ajustes.",
                game.display()
            );
        }
    }
    Ok(())
}

pub fn validate_sk_data(config: &Config) -> Result<()> {
    if config.kind != "sk" || config.sk_data_dir.is_empty() {
        return Ok(());
    }
    let dir = Path::new(&config.sk_data_dir);
    ensure!(config.args.is_empty(), "Elige entre la carpeta de datos de SKlauncher 3.2 y los argumentos personalizados. No se pueden aplicar ambos.");
    ensure!(dir.is_absolute() && dir.parent().is_some() && dir.is_dir() &&
        (dir.join("sklauncher").is_dir() || dir.join("launcher_profiles.json").is_file() || dir.join("sklauncher_profiles.json").is_file()),
        "No se reconocen datos de SKlauncher clásico. Elige la carpeta que ya usabas con --workDir o pulsa Usar predeterminada.");
    Ok(())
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
    if app.kind == "sk" {
        validate_sk_game(instance)?;
        validate_sk_data(config)?;
        let stem = app
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        ensure!(!stem.contains("setup") && !stem.contains("installer") && !stem.contains("uninstall"),
            "Has elegido el instalador. Selecciona el ejecutable o JAR de SKlauncher que usas para jugar.");
        let unsafe_redirect = config.args.iter().enumerate().any(|(i, arg)| {
            let flag = arg.trim();
            let value = if flag.eq_ignore_ascii_case("--workDir") {
                config.args.get(i + 1).map(String::as_str)
            } else {
                flag.split_once('=')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("--workDir"))
                    .map(|(_, v)| v)
            };
            value.is_some_and(|v| v.contains("{instance}"))
        });
        ensure!(!unsafe_redirect,
            "Vincular --workDir a la instancia cambia la sesión de SKlauncher. Borra esos argumentos en Ajustes y configura la carpeta de juego en SKlauncher.");
    }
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
    } else if app.kind == "sk" {
        // --workDir relocates the entire 3.x launcher, including login state.
        // 4.x manages the selected instance in its own library.
        if config.kind == "sk" && !config.sk_data_dir.is_empty() {
            args.extend(["--workDir".into(), config.sk_data_dir.clone()]);
        }
    } else if app.kind == "official" {
        args.extend(["--workDir".into(), instance.to_string_lossy().into_owned()]);
    }
    Ok(Plan {
        kind: app.kind.clone(),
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
    std::thread::sleep(std::time::Duration::from_millis(if p.kind == "sk" {
        850
    } else {
        220
    }));
    if let Some(status) = child.try_wait()? {
        ensure!(
            status.success(),
            "{} se cerró con el código {status}. Comprueba su configuración y la versión de Java.",
            p.name
        );
    }
    if p.kind == "sk" {
        return Ok(format!(
            "Se solicitó abrir SKlauncher. Elige la instancia NeoForge 21.1.268 que usa {}.",
            instance.display()
        ));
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
    fn versioned_sk_picks_numeric_release_only() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("SKlauncher");
        fs::create_dir(&dir).unwrap();
        for name in [
            "SKlauncher-3.9.jar",
            "SKlauncher-3.10.jar",
            "SKlauncher-3.10.exe",
            "SKlauncher-9.0-setup.exe",
            "SKlauncher-8.0.bat",
            "other-11.0.exe",
        ] {
            fs::write(dir.join(name), b"fixture").unwrap();
        }
        fs::create_dir(dir.join("SKlauncher-10.0.exe")).unwrap();
        assert_eq!(versioned_sk(&dir), Some(dir.join("SKlauncher-3.10.exe")));
    }

    #[test]
    fn portable_bin_and_bom_metadata_work_without_an_explicit_exe() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("Mi carpeta");
        let exe = data.join("bin/PrismLauncher.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"fixture").unwrap();
        fs::write(data.join("portable.txt"), b"").unwrap();
        fs::write(
            data.join("prismlauncher.cfg"),
            "\u{feff}InstanceDir=./instances\n",
        )
        .unwrap();
        // Deliberately use a mixed slash so selecting a manually typed path
        // still matches the path serialized for the instance chooser.
        let root = data.join("instances/My ID");
        let game = root.join("minecraft");
        fs::create_dir_all(&game).unwrap();
        fs::write(root.join("instance.cfg"), "\u{feff}name=Display\n").unwrap();
        fs::write(
            root.join("mmc-pack.json"),
            concat!(
                "\u{feff}",
                r#"{"components":[{"uid":"net.minecraft","version":"","cachedVersion":"1.21.1"}]}"#
            ),
        )
        .unwrap();
        let cfg = Config {
            root: game.to_string_lossy().into_owned(),
            ..Config::default()
        };
        let known = discover(temp.path(), &cfg);
        let info = known["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["path"] == json!(game))
            .unwrap_or_else(|| panic!("Missing game folder {game:?} in {known}"));
        assert_eq!(info["name"], "Display");
        assert_eq!(info["version"], "1.21.1");
        let p = command_plan(temp.path(), &game, &cfg).unwrap();
        assert_eq!(p.program, exe);
        assert_eq!(p.args[1], data.to_string_lossy().as_ref());
        assert_eq!(p.args[3], "My ID");
    }

    #[test]
    fn sibling_instance_folder_resolves_to_a_clean_path() {
        let (dir, cfg) = fixture("multimc", "MultiMC.exe");
        let data = dir.path().join("launcher");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("multimc.cfg"), "InstanceDir=../Mis juegos\n").unwrap();
        assert_eq!(
            instances_dir(&cfg.kind, &data),
            dir.path().join("Mis juegos")
        );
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
    fn sk_library_recognizes_game_folders_and_never_treats_library_as_profile() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let library = base.join(".sklauncher/instances");
        let nested = library.join("RPG con espacios").join(".minecraft");
        let plain = library.join("Otro");
        fs::create_dir_all(nested.join("mods")).unwrap();
        fs::create_dir_all(plain.join("saves")).unwrap();
        fs::create_dir_all(library.join("empty")).unwrap();
        assert!(validate_sk_game(&nested).is_ok());
        assert!(validate_sk_game(nested.parent().unwrap()).is_err());
        assert!(validate_sk_game(&nested.join("mods")).is_err());
        assert!(validate_sk_game(&library).is_err());
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        sk_instances(
            base,
            &Config::default(),
            &[base.to_owned(), base.to_owned()],
            &mut seen,
            &mut found,
        );
        assert_eq!(found.len(), 2);
        let cfg = Config {
            kind: "sk".into(),
            root: r".sklauncher\instances\RPG con espacios\.minecraft".into(),
            ..Config::default()
        };
        let known = discover(base, &cfg);
        assert!(known["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["path"] == json!(base.join(&cfg.root))));
        assert!(found.iter().any(|x| x.path == nested && x.kind == "sk"));
        assert!(found.iter().any(|x| x.path == plain));
    }

    #[test]
    fn sk_classic_uses_explicit_existing_data_and_never_invents_an_account_directory() {
        let (dir, mut config) = fixture("sk", "SKlauncher.exe");
        let data = dir.path().join("Mis datos");
        let mc = dir.path().join("Instancia");
        fs::create_dir(&mc).unwrap();
        config.sk_data_dir = data.to_string_lossy().into_owned();
        assert!(plan(dir.path(), &mc, &config).is_err());
        assert!(!data.exists());
        fs::create_dir_all(data.join("sklauncher")).unwrap();
        assert_eq!(
            plan(dir.path(), &mc, &config).unwrap()["args"],
            json!(["--workDir", data])
        );
        config.kind = "auto".into();
        assert_eq!(plan(dir.path(), &mc, &config).unwrap()["args"], json!([]));
        config.args = vec!["--workDir".into(), "{instance}".into()];
        assert!(plan(dir.path(), &mc, &config).is_err());
    }

    #[test]
    fn sk_installer_is_not_a_game_launcher() {
        let (dir, config) = fixture("auto", "SKlauncher-Setup.exe");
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
        assert_eq!(p["args"], json!(["-jar", config.executable]));
        config.args = vec!["--id={id}".into(), "{instance}".into()];
        config.instance_id = "Nombre con espacios".into();
        let p = plan(dir.path(), &mc, &config).unwrap();
        assert_eq!(p["args"][2], "--id=Nombre con espacios");
        assert_eq!(p["args"][3], json!(mc));
    }
}

#[cfg(test)]
#[test]
fn only_official_uses_game_directory_as_workdir() {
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
        assert_eq!(p["kind"], kind);
        if kind == "sk" {
            assert_eq!(p["args"], json!([]));
        } else {
            assert_eq!(p["args"], json!(["--workDir", mc]));
        }
        assert_eq!(p["direct"], false)
    }
}
