//! Local developer checkout and private GitHub client. All downloaded paths are
//! validated, staged next to the instance and applied with an undo log.
use anyhow::{anyhow, bail, ensure, Context, Result};
use chrono::Utc;
use reqwest::{
    blocking::{Client, Response},
    redirect::Policy,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tempfile::TempDir;
use walkdir::WalkDir;

const REPO: &str = "HadoGG/levelup-plus-rpg";
const BRANCH: &str = "main";
const BUNDLED: &str = include_str!("../mods-manifest.json");
const STATE: &str = ".levelup-sync.json";
const MANIFEST: &str = "mods-manifest.json";
const MAX_ARCHIVE: u64 = 4 * 1024 * 1024 * 1024;
const CLIENT_ONLY: [&str; 5] = [
    "SmoothPlayerAnimations_Neoforge_1.21.1_2.1.0.jar",
    "notenoughanimations-neoforge-1.12.8-mc1.21.1.jar",
    "xaerominimap-neoforge-1.21.1-26.6.0.jar",
    "SimplyTooltips-neoforge-1.21.1-0.1.5.jar",
    "SimplyTooltips-neoforge-0.1.5.jar",
];
type Log<'a> = &'a dyn Fn(&str, &str);
type Hashes = BTreeMap<String, String>;

#[derive(Default, Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
struct Mod {
    file: String,
    side: String,
    size: u64,
    sha1: String,
    url: String,
    // Git blob IDs include a header. They are not the raw Modrinth SHA-1.
    #[serde(skip)]
    blob_id: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    neoforge: String,
    mc_version: String,
    #[serde(default)]
    updated_at: String,
    mods: Vec<Mod>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct State {
    commit: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    source_commit: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    manifest_hash: String,
    updated_at: String,
    managed: Hashes,
}
fn dev(root: &Path) -> bool {
    root.join(".git").exists() && root.join("cliente").is_dir()
}
pub fn instance(root: &Path) -> PathBuf {
    if dev(root) {
        root.join("cliente")
    } else {
        root.to_owned()
    }
}
fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    let f = File::open(file).ok()?;
    if f.metadata().ok()?.len() > 16_777_216 {
        return None;
    }
    serde_json::from_reader(io::BufReader::new(f)).ok()
}
fn read_manifest(root: &Path) -> Manifest {
    let bundled: Manifest = serde_json::from_str(BUNDLED).expect("Manifiesto integrado inválido");
    let mut paths = [
        instance(root).join(MANIFEST),
        root.join("launcher").join(MANIFEST),
    ];
    if dev(root) {
        paths.swap(0, 1);
    }
    for path in paths {
        let Some(mut active) = read_json::<Manifest>(&path) else {
            continue;
        };
        active
            .mods
            .retain(|m| is_jar(&m.file) && valid_name(&m.file));
        if active.mods.is_empty() {
            continue;
        }
        for m in &mut active.mods {
            if let Some(b) = bundled
                .mods
                .iter()
                .find(|b| b.file == m.file && (m.sha1.is_empty() || m.sha1 == b.sha1))
            {
                if m.url.is_empty() {
                    m.url.clone_from(&b.url)
                }
                if m.sha1.is_empty() {
                    m.sha1.clone_from(&b.sha1)
                }
                if m.size == 0 {
                    m.size = b.size
                }
            }
        }
        return active;
    }
    bundled
}
// A full commit and the bytes written with it must still match. A manual
// rebuild or a partial sync cannot turn a local override into a trusted mod.
fn synced_mods(inst: &Path, state: &State, sha: &str) -> Option<Vec<Mod>> {
    if sha.len() != 40 || state.source_commit != sha || state.manifest_hash.is_empty() {
        return None;
    }
    let path = safe_path(inst, Path::new(MANIFEST)).ok()?;
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(16_777_217).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 16_777_216 || format!("{:x}", Sha1::digest(&bytes)) != state.manifest_hash {
        return None;
    }
    let manifest: Manifest = serde_json::from_slice(&bytes).ok()?;
    if manifest.mods.is_empty()
        || manifest
            .mods
            .iter()
            .any(|m| !valid_name(&m.file) || !is_jar(&m.file) || m.sha1.len() != 40)
    {
        return None;
    }
    Some(manifest.mods)
}
fn is_client(file: &str, list: &[Mod]) -> bool {
    CLIENT_ONLY.iter().any(|f| f.eq_ignore_ascii_case(file))
        || list
            .iter()
            .any(|m| m.file.eq_ignore_ascii_case(file) && m.side == "client")
}
fn is_jar(file: &str) -> bool {
    file.to_ascii_lowercase().ends_with(".jar")
}
fn hash(path: &Path) -> Result<String> {
    file_digest(path, false)
}
fn file_digest(path: &Path, git_blob: bool) -> Result<String> {
    let mut reader =
        File::open(path).with_context(|| format!("No se pudo leer {}", path.display()))?;
    let mut digest = Sha1::new();
    if git_blob {
        digest.update(format!("blob {}\0", reader.metadata()?.len()));
    }
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn matches_mod(path: &Path, expected: &Mod, verify: bool) -> Result<bool> {
    if expected.size > 0 && expected.size != path.metadata()?.len() {
        return Ok(false);
    }
    if !verify {
        return Ok(true);
    }
    if let Some(blob) = &expected.blob_id {
        return Ok(blob.eq_ignore_ascii_case(&file_digest(path, true)?));
    }
    Ok(expected.sha1.is_empty() || expected.sha1.eq_ignore_ascii_case(&hash(path)?))
}
fn valid_name(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with([' ', '.'])
        || s.contains([':', '/', '\\', '?', '*', '"', '<', '>', '|'])
        || s.chars().any(char::is_control)
    {
        return false;
    }
    let name = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        name.as_str(),
        "AUX" | "NUL" | "CON" | "PRN" | "CONIN$" | "CONOUT$"
    ) && !((name.starts_with("COM") || name.starts_with("LPT"))
        && name[3..].chars().count() == 1
        && name[3..].chars().next().is_some_and(|c| c.is_numeric()))
}
pub(crate) fn ordinary(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) => ensure!(
            m.file_attributes() & 0x400 == 0,
            "No se admiten enlaces o uniones de carpeta en {}",
            path.display()
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
pub(crate) fn safe_path(root: &Path, rel: &Path) -> Result<PathBuf> {
    ordinary(root)?;
    let mut path = root.to_owned();
    ensure!(!rel.as_os_str().is_empty(), "Ruta vacía");
    for part in rel.components() {
        let Component::Normal(name) = part else {
            bail!("Ruta no válida en el pack")
        };
        ensure!(
            valid_name(name.to_str().unwrap_or("")),
            "Nombre no válido en el pack"
        );
        path.push(name);
        ordinary(&path)?;
    }
    Ok(path)
}
fn jars(dir: &Path) -> Result<Vec<String>> {
    ordinary(dir)?;
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut files = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if is_jar(&name) && e.file_type()?.is_file() {
            ordinary(&e.path())?;
            files.push(name)
        }
    }
    files.sort_by_key(|s| s.to_ascii_lowercase());
    Ok(files)
}
pub(crate) fn remove_mod(base: &Path, file: &str, log: Log<'_>) -> Result<()> {
    ensure!(valid_name(file) && is_jar(file), "Elige un mod JAR válido.");
    let rel = Path::new("mods").join(file);
    let path = safe_path(base, &rel)?;
    ensure!(path.is_file(), "El mod ya no está en esta instancia.");
    let mut tx = Transaction::new(base)?;
    // Even an unmodified pack file must go to a persistent backup.
    tx.state.managed.remove(&key(&rel));
    tx.stage(&rel, None, None)?;
    ensure!(
        tx.changes.len() == 1 && tx.changes[0].save,
        "El archivo cambió."
    );
    tx.apply(log)
        .context("Cierra Minecraft y comprueba los permisos de la carpeta")?;
    log("ok", &format!("Mod retirado con respaldo: {file}"));
    Ok(())
}

fn repo_mods(root: &Path, verify: bool) -> Result<Vec<Mod>> {
    let mut mods = BTreeMap::new();
    for (dir, side) in [("mods", "both"), ("client_mods", "client")] {
        for file in jars(&root.join(dir))? {
            let path = root.join(dir).join(&file);
            let sha1 = if verify { hash(&path)? } else { String::new() };
            mods.insert(
                file.to_ascii_lowercase(),
                Mod {
                    file,
                    side: side.into(),
                    size: path.metadata()?.len(),
                    sha1,
                    ..Mod::default()
                },
            );
        }
    }
    Ok(mods.into_values().collect())
}

// A token is only ever sent to api.github.com. Follow the archive redirect
// ourselves and discard the signed URL from error messages.
fn http() -> Result<Client> {
    http_timeout(35)
}
fn http_timeout(seconds: u64) -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("LEVEL-UP-RPG-Launcher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(seconds))
        .https_only(true)
        .redirect(Policy::none())
        .build()?)
}
fn api(client: &Client, token: &str, path: &str) -> Result<Response> {
    ensure!(
        !token.trim().is_empty(),
        "Conecta GitHub para acceder al repositorio privado."
    );
    let r = client
        .get(format!("https://api.github.com/{path}"))
        .bearer_auth(token.trim())
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|e| e.without_url())
        .context("No se pudo contactar con GitHub")?;
    match r.status().as_u16() {
        200|302 => Ok(r),
        401 => bail!("GitHub rechazó el token. Comprueba si ha caducado."),
        403|429 => bail!("GitHub denegó la solicitud. Comprueba los permisos y el límite de consultas."),
        404 => bail!("No hay acceso a {REPO} o a su rama {BRANCH}. Revisa la invitación y los permisos de lectura."),
        n => bail!("GitHub devolvió HTTP {n}."),
    }
}
pub fn login(token: &str) -> Result<String> {
    let c = http()?;
    let u: Value = api(&c, token, "user")?.json()?;
    let user = u["login"]
        .as_str()
        .context("GitHub no devolvió el usuario")?;
    latest(&c, token)?;
    Ok(user.to_owned())
}
fn latest(c: &Client, token: &str) -> Result<String> {
    // The exact ref is small even when a commit changes many large files.
    let v: Value = api(c, token, &format!("repos/{REPO}/git/ref/heads/{BRANCH}"))?.json()?;
    let sha = v["object"]["sha"]
        .as_str()
        .context("Falta el identificador de la versión")?;
    ensure!(
        sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "Identificador de versión inválido"
    );
    Ok(sha.to_owned())
}
fn remote_mods(c: &Client, token: &str, sha: &str) -> Result<Vec<Mod>> {
    let r: Value = api(
        c,
        token,
        &format!("repos/{REPO}/git/trees/{sha}?recursive=1"),
    )?
    .json()?;
    parse_remote_mods(&r)
}
fn parse_remote_mods(r: &Value) -> Result<Vec<Mod>> {
    ensure!(
        r["truncated"] != true,
        "GitHub devolvió una lista parcial del pack."
    );
    let mut mods: BTreeMap<String, Mod> = BTreeMap::new();
    for it in r["tree"]
        .as_array()
        .context("Falta la lista de archivos de GitHub")?
    {
        if it["type"] != "blob" || it["mode"] == "120000" {
            continue;
        }
        let Some((dir, file)) = it["path"].as_str().and_then(|s| s.split_once('/')) else {
            continue;
        };
        if !matches!(dir, "mods" | "client_mods") || !is_jar(file) || !valid_name(file) {
            continue;
        }
        let key = file.to_ascii_lowercase();
        if dir == "mods" && mods.contains_key(&key) {
            continue;
        }
        let side = if dir == "client_mods" {
            "client"
        } else {
            "both"
        };
        let blob = it["sha"]
            .as_str()
            .context("Falta la huella de un mod en GitHub.")?;
        ensure!(
            blob.len() == 40 && blob.bytes().all(|b| b.is_ascii_hexdigit()),
            "Huella de archivo inválida en GitHub."
        );
        mods.insert(
            key,
            Mod {
                file: file.into(),
                side: side.into(),
                size: it["size"].as_u64().unwrap_or(0),
                blob_id: Some(blob.into()),
                ..Mod::default()
            },
        );
    }
    ensure!(!mods.is_empty(), "GitHub no devolvió ningún mod válido.");
    Ok(mods.into_values().collect())
}
fn download(c: &Client, token: &str, sha: &str, dest: &Path, log: Log<'_>) -> Result<()> {
    let r = api(c, token, &format!("repos/{REPO}/zipball/{sha}"))?;
    let mut r = if r.status().is_redirection() {
        let uri = reqwest::Url::parse(
            r.headers()
                .get("location")
                .context("Falta la descarga de GitHub")?
                .to_str()?,
        )?;
        ensure!(
            uri.scheme() == "https" && uri.host_str() == Some("codeload.github.com"),
            "Servidor de descarga inesperado"
        );
        c.get(uri)
            .timeout(Duration::from_secs(1200))
            .send()
            .map_err(|e| e.without_url())?
    } else {
        r
    };
    ensure!(
        r.status().is_success(),
        "Descarga interrumpida por GitHub (HTTP {}).",
        r.status()
    );
    let expected_size = r.content_length().filter(|v| *v != 0);
    let parent = dest.parent().context("Destino de descarga incorrecto.")?;
    if let Some(size) = expected_size {
        ensure!(size <= MAX_ARCHIVE, "El archivo supera el límite de 4 GiB.");
        crate::storage::require_space(parent, size)?;
    }
    let mut file = File::create(dest)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    let mut next = 16u64 * 1024 * 1024;
    loop {
        let n = r
            .read(&mut buf)
            .map_err(|_| anyhow!("Se interrumpió la descarga. Inténtalo de nuevo."))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(
            total <= MAX_ARCHIVE,
            "El archivo supera el límite de 4 GiB."
        );
        file.write_all(&buf[..n]).context(
            "No se pudo guardar la descarga. Comprueba el espacio libre y los permisos.",
        )?;
        if total >= next {
            let mib = total / 1_048_576;
            let msg = match expected_size {
                Some(size) => format!("Descargando el pack · {} % · {mib} MiB", total * 100 / size),
                None => format!("Descargados {mib} MiB de GitHub"),
            };
            log("info", &msg);
            next += 32 * 1_048_576;
        }
    }
    ensure!(total > 0, "La descarga de GitHub llegó vacía.");
    Ok(())
}
fn ignored_script(s: &str) -> bool {
    matches!(
        s.to_lowercase().as_str(),
        "logs" | "probe" | "exported" | "local"
    )
}
fn archive_entry(name: &str) -> Result<Option<(&str, &str)>> {
    let (prefix, path) = name
        .split_once('/')
        .context("Estructura de ZIP inesperada")?;
    ensure!(
        valid_name(prefix) && path.split('/').all(valid_name),
        "Ruta insegura en el ZIP"
    );
    let Some((dir, sub)) = path.split_once('/') else {
        return Ok(None);
    };
    let keep = match dir {
        "mods" | "client_mods" => !sub.contains('/') && is_jar(sub),
        "kubejs" => !sub.split('/').any(ignored_script),
        "config" => true,
        "launcher" => sub == MANIFEST,
        _ => false,
    };
    Ok(keep.then_some((prefix, path)))
}
fn unpack(zip_file: &Path, dest: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(zip_file)?)
        .context("El archivo de GitHub no es un ZIP válido")?;
    ensure!(
        zip.len() <= 150_000,
        "El archivo contiene demasiados elementos."
    );
    let mut bytes = 0u64;
    let mut required = 0u64;
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i)?;
        if !e.is_dir() && archive_entry(e.name())?.is_some() {
            required = required.saturating_add(e.size());
            ensure!(
                required <= MAX_ARCHIVE * 2,
                "El pack extraído supera los 8 GiB."
            );
        }
    }
    crate::storage::require_space(dest, required)?;
    let mut folder = None;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        if e.is_dir() {
            continue;
        }
        let Some((prefix, rel)) = archive_entry(e.name())? else {
            continue;
        };
        ensure!(
            folder.get_or_insert_with(|| prefix.to_owned()) == prefix,
            "El ZIP contiene varias raíces."
        );
        ensure!(
            e.unix_mode().unwrap_or(0) & 0o170000 != 0o120000,
            "Enlace simbólico en el ZIP."
        );
        let path = safe_path(dest, Path::new(rel))?;
        fs::create_dir_all(path.parent().unwrap())?;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let limit = e.size();
        ensure!(
            limit <= MAX_ARCHIVE * 2 - bytes,
            "El pack extraído supera los 8 GiB."
        );
        let n = io::copy(&mut (&mut e).take(limit + 1), &mut out)?;
        ensure!(n == limit, "Tamaño de archivo incorrecto en el ZIP.");
        bytes += n;
    }
    ensure!(bytes > 0, "No se encontraron archivos del pack en GitHub.");
    Ok(())
}

// Files previously managed by this launcher can be replaced without keeping
// a duplicate. A manual change, custom mod or script is always recoverable.
struct Change {
    rel: PathBuf,
    staged: Option<PathBuf>,
    old: Option<PathBuf>,
    before: Option<String>,
    save: bool,
}
struct Transaction {
    base: PathBuf,
    temp: TempDir,
    changes: Vec<Change>,
    state: State,
    backup: PathBuf,
}
fn key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}
impl Transaction {
    fn new(base: &Path) -> Result<Self> {
        ensure!(
            base.is_absolute() && base.parent().is_some(),
            "Elige una carpeta de instancia, no la raíz de la unidad."
        );
        ordinary(base)?;
        fs::create_dir_all(base)?;
        let temp = tempfile::Builder::new()
            .prefix(".levelup-")
            .tempdir_in(base)?;
        let backup =
            Path::new(".levelup-respaldo").join(Utc::now().format("%Y%m%d-%H%M%S-%f").to_string());
        let state = read_json(&base.join(STATE)).unwrap_or_default();
        Ok(Self {
            base: base.into(),
            temp,
            changes: Vec::new(),
            state,
            backup,
        })
    }
    fn stage(&mut self, rel: &Path, source: Option<&Path>, digest: Option<&str>) -> Result<()> {
        self.stage_file(rel, source, digest, None)
    }
    fn stage_file(
        &mut self,
        rel: &Path,
        source: Option<&Path>,
        digest: Option<&str>,
        download: Option<&TempDir>,
    ) -> Result<()> {
        let dst = safe_path(&self.base, rel)?;
        ensure!(
            !dst.exists() || dst.is_file(),
            "Un directorio ocupa el lugar de {}",
            dst.display()
        );
        let id = key(rel);
        let before = if dst.exists() {
            Some(hash(&dst)?)
        } else {
            None
        };
        let save = before.is_some()
            && rel != Path::new(STATE)
            && before.as_ref() != self.state.managed.get(&id);
        let staged = if let Some(src) = source {
            ordinary(src)?;
            let sha = match digest {
                Some(v) => v.to_owned(),
                None => hash(src)?,
            };
            if rel != Path::new(STATE) {
                self.state.managed.insert(id, sha.clone());
            }
            if before.as_ref() == Some(&sha) {
                return Ok(());
            }
            let tmp = self.temp.path().join(format!("new-{}", self.changes.len()));
            // Only consume files from our own temporary ZIP extraction. A
            // checkout or a local server's source must always remain intact.
            if let Some(dir) = download {
                ensure!(
                    src.starts_with(dir.path().join("pack")),
                    "Descarga no válida."
                );
                fs::rename(src, &tmp)?;
            } else {
                fs::copy(src, &tmp)?;
            }
            ensure!(
                hash(&tmp)? == sha,
                "El archivo cambió mientras se copiaba. Vuelve a intentarlo."
            );
            Some(tmp)
        } else {
            self.state.managed.remove(&id);
            if before.is_none() {
                return Ok(());
            }
            None
        };
        let old = if save {
            Some(safe_path(&self.base, &self.backup.join(rel))?)
        } else {
            before
                .as_ref()
                .map(|_| self.temp.path().join(format!("old-{}", self.changes.len())))
        };
        self.changes.push(Change {
            rel: rel.into(),
            staged,
            old,
            before,
            save,
        });
        Ok(())
    }
    fn json(&mut self, rel: &str, value: &impl Serialize) -> Result<()> {
        let path = self.temp.path().join("json");
        fs::write(&path, serde_json::to_vec_pretty(value)?)?;
        self.stage(Path::new(rel), Some(&path), None)
    }
    fn save_state(&mut self) -> Result<()> {
        self.state.updated_at = Utc::now().to_rfc3339();
        let path = self.temp.path().join("state");
        fs::write(&path, serde_json::to_vec_pretty(&self.state)?)?;
        self.stage(Path::new(STATE), Some(&path), None)
    }
    fn apply(self, log: Log<'_>) -> Result<()> {
        let mut undo: Vec<(PathBuf, Option<PathBuf>, bool)> = vec![];
        let op = (|| -> Result<()> {
            for c in &self.changes {
                let dst = safe_path(&self.base, &c.rel)?;
                fs::create_dir_all(dst.parent().unwrap())?;
                if let Some(old) = &c.old {
                    if c.save {
                        // The user may leave the review dialog open for a while.
                        // Revalidate the whole backup path immediately before use.
                        safe_path(&self.base, &self.backup.join(&c.rel))?;
                    }
                    ensure!(Some(hash(&dst)?)==c.before, "Otro proceso modificó {} durante la actualización. Cierra el juego y vuelve a intentarlo.",dst.display());
                    fs::create_dir_all(old.parent().unwrap())?;
                    ensure!(!old.exists(), "Ya existe un respaldo con el mismo nombre.");
                    fs::rename(&dst, old).with_context(|| {
                        format!(
                            "Cierra Minecraft y los archivos abiertos antes de actualizar {}",
                            dst.display()
                        )
                    })?;
                } else {
                    ensure!(
                        !dst.exists(),
                        "Otro proceso está actualizando esta instancia."
                    );
                }
                undo.push((dst.clone(), c.old.clone(), false));
                if let Some(src) = &c.staged {
                    fs::rename(src, &dst)?;
                    undo.last_mut().unwrap().2 = true;
                }
            }
            Ok(())
        })();
        if let Err(err) = op {
            let mut failed = false;
            for (dst, old, written) in undo.into_iter().rev() {
                if written && fs::remove_file(&dst).is_err() {
                    failed = true;
                    continue;
                }
                if let Some(p) = old {
                    failed |= fs::rename(p, dst).is_err()
                }
            }
            if failed {
                let keep = self.temp.keep();
                bail!(
                    "No se pudo restaurar todo. Conserva {} y {}. {err:#}",
                    keep.display(),
                    self.base.join(self.backup).display()
                );
            }
            return Err(err);
        }
        let saved = self.changes.iter().filter(|c| c.save).count();
        if saved > 0 {
            log(
                "warn",
                &format!(
                    "{saved} archivos anteriores conservados en {}",
                    self.base.join(self.backup).display()
                ),
            )
        }
        Ok(())
    }
}
fn tree(folder: &Path, script: bool) -> Result<Vec<PathBuf>> {
    ordinary(folder)?;
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut files = vec![];
    for f in WalkDir::new(folder)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !script || !ignored_script(&e.file_name().to_string_lossy()))
    {
        let f = f?;
        ordinary(f.path())?;
        if f.file_type().is_file() {
            files.push(f.path().strip_prefix(folder)?.to_owned())
        }
    }
    Ok(files)
}
fn sync_tree(tx: &mut Transaction, src: &Path, dir: &str) -> Result<()> {
    let input = src.join(dir);
    if !input.is_dir() {
        return Ok(());
    }
    let mirror = dir == "kubejs";
    let mut expected = BTreeSet::new();
    for file in tree(&input, mirror)? {
        let rel = Path::new(dir).join(&file);
        ensure!(
            expected.insert(key(&file)),
            "Archivos duplicados en el pack."
        );
        tx.stage(&rel, Some(&input.join(file)), None)?;
    }
    if mirror && !expected.is_empty() {
        for file in tree(&tx.base.join(dir), true)? {
            if !expected.contains(&key(&file)) {
                tx.stage(&Path::new(dir).join(file), None, None)?
            }
        }
    }
    Ok(())
}
type Ask<'a> = &'a dyn Fn(Vec<Value>) -> Result<Vec<String>>;

fn conflicts(tx: &mut Transaction, ask: Ask<'_>, log: Log<'_>) -> Result<()> {
    let mut items = vec![];
    for change in &tx.changes {
        if change.before.is_some() && change.rel.starts_with("mods") {
            items.push(json!({"file":change.rel.file_name().unwrap().to_string_lossy(),"different":change.staged.is_some()}));
        }
    }
    if items.is_empty() {
        return Ok(());
    }
    let keep = ask(items.clone())?;
    ensure!(
        keep.iter()
            .all(|name| items.iter().any(|m| m["file"] == *name)),
        "Selección de mods no válida."
    );
    let mut changes = Vec::new();
    for mut change in tx.changes.drain(..) {
        if change.before.is_some() && change.rel.starts_with("mods") {
            let file = change.rel.file_name().unwrap().to_string_lossy();
            if keep.iter().any(|v| v == &file) {
                tx.state.managed.remove(&key(&change.rel));
                log("ok", &format!("Se conserva {file}"));
                continue;
            }
            change.save = true;
            change.old = Some(safe_path(&tx.base, &tx.backup.join(&change.rel))?);
        }
        changes.push(change);
    }
    tx.changes = changes;
    Ok(())
}
fn sync_source(src: &Path, dest: &Path, commit: &str, log: Log<'_>, ask: Ask<'_>) -> Result<()> {
    sync_pack(src, dest, commit, log, ask, None)
}
fn sync_pack(
    src: &Path,
    dest: &Path,
    commit: &str,
    log: Log<'_>,
    ask: Ask<'_>,
    download: Option<&TempDir>,
) -> Result<()> {
    let mut mods = repo_mods(src, true)?;
    ensure!(
        !mods.is_empty(),
        "El repositorio no contiene mods. La instancia se conserva intacta."
    );
    let mut manifest = read_manifest(src);
    let mut tx = Transaction::new(dest)?;
    let mut expected = BTreeSet::new();
    for m in &mut mods {
        let from = if m.side == "client" {
            "client_mods"
        } else {
            "mods"
        };
        let src_file = src.join(from).join(&m.file);
        if m.size < 1024 {
            let bytes = fs::read(&src_file)?;
            ensure!(
                !bytes.is_empty() && !bytes.starts_with(b"version https://git-lfs.github.com/"),
                "El archivo {} está vacío o es un puntero Git LFS. No se aplicó la actualización.",
                m.file
            );
        }
        if let Some(old) = manifest
            .mods
            .iter()
            .find(|x| x.file == m.file && (x.sha1.is_empty() || x.sha1 == m.sha1))
        {
            m.url.clone_from(&old.url);
        }
        if is_client(&m.file, &manifest.mods) {
            m.side = "client".into()
        }
        expected.insert(m.file.to_ascii_lowercase());
        tx.stage_file(
            &Path::new("mods").join(&m.file),
            Some(&src_file),
            Some(&m.sha1),
            download,
        )?;
    }
    for name in jars(&dest.join("mods"))? {
        if !expected.contains(&name.to_ascii_lowercase()) {
            tx.stage(&Path::new("mods").join(&name), None, None)?
        }
    }
    conflicts(&mut tx, ask, log)?;
    sync_tree(&mut tx, src, "kubejs")?;
    sync_tree(&mut tx, src, "config")?;
    manifest.mods = mods;
    manifest.updated_at = Utc::now().to_rfc3339();
    tx.json(MANIFEST, &manifest)?;
    tx.state.commit = commit.get(..7).unwrap_or(commit).into();
    if commit.len() == 40 {
        tx.state.source_commit = commit.into();
        tx.state.manifest_hash = tx.state.managed[MANIFEST].clone();
    } else {
        tx.state.source_commit.clear();
        tx.state.manifest_hash.clear();
    }
    tx.save_state()?;
    tx.apply(log)?;
    log(
        "ok",
        &format!(
            "{} mods verificados. Versión {} aplicada.",
            manifest.mods.len(),
            commit.get(..7).unwrap_or(commit)
        ),
    );
    Ok(())
}
fn remote_sync(root: &Path, token: &str, log: Log<'_>, ask: Ask<'_>) -> Result<()> {
    let c = http()?;
    let sha = latest(&c, token)?;
    log("info", &format!("Descargando {REPO} · {}", &sha[..7]));
    ordinary(root)?;
    fs::create_dir_all(root)?;
    let tmp = tempfile::Builder::new()
        .prefix(".levelup-download-")
        .tempdir_in(root)?;
    fs::write(tmp.path().join(".descarga-levelup"), b"LEVELUP-2.1")?;
    let archive = tmp.path().join("repo.zip");
    let source = tmp.path().join("pack");
    download(&c, token, &sha, &archive, log)?;
    log("info", "Preparando mods, scripts y configuración…");
    unpack(&archive, &source)?;
    fs::remove_file(archive)?;
    sync_pack(&source, root, &sha, log, ask, Some(&tmp))
}
fn rebuild(root: &Path, log: Log<'_>) -> Result<()> {
    let inst = instance(root);
    let dir = inst.join("mods");
    let mut mf = read_manifest(root);
    let mut mods = vec![];
    let only_client = if dev(root) {
        jars(&root.join("client_mods"))?
    } else {
        vec![]
    };
    for file in jars(&dir)? {
        let path = dir.join(&file);
        let sha1 = hash(&path)?;
        let url = mf
            .mods
            .iter()
            .find(|m| m.file == file && m.sha1 == sha1)
            .map(|m| m.url.clone())
            .unwrap_or_default();
        let side = if is_client(&file, &mf.mods) || only_client.contains(&file) {
            "client"
        } else {
            "both"
        };
        mods.push(Mod {
            file,
            side: side.into(),
            sha1,
            size: path.metadata()?.len(),
            url,
            blob_id: None,
        });
    }
    ensure!(
        !mods.is_empty(),
        "No se encontraron mods en {}",
        dir.display()
    );
    log(
        "info",
        &format!("Buscando {} archivos en Modrinth por SHA-1…", mods.len()),
    );
    let c = http()?;
    for group in mods.chunks_mut(400) {
        let hashes: Vec<_> = group.iter().map(|m| &m.sha1).collect();
        let query = c
            .post("https://api.modrinth.com/v2/version_files")
            .json(&json!({"hashes":hashes,"algorithm":"sha1"}))
            .send()
            .and_then(Response::error_for_status)
            .and_then(Response::json::<Value>);
        match query {
            Ok(data) => {
                for m in group {
                    if let Some(url) = data[&m.sha1]["files"]
                        .as_array()
                        .and_then(|files| {
                            files.iter().find(|item| item["hashes"]["sha1"] == m.sha1)
                        })
                        .and_then(|item| item["url"].as_str())
                    {
                        m.url = url.into()
                    }
                }
            }
            Err(_) => log(
                "warn",
                "Modrinth no respondió. Se conservarán las URL ya verificadas.",
            ),
        }
    }
    let base = if dev(root) {
        safe_path(root, Path::new("launcher"))?
    } else {
        inst
    };
    mf.mods = mods;
    mf.updated_at = Utc::now().to_rfc3339();
    let mut tx = Transaction::new(&base)?;
    tx.json(MANIFEST, &mf)?;
    tx.apply(log)?;
    let urls = mf.mods.iter().filter(|m| !m.url.is_empty()).count();
    log(
        "ok",
        &format!(
            "Manifiesto guardado con {} mods y {urls} URL.",
            mf.mods.len()
        ),
    );
    Ok(())
}
fn server_script(root: &Path) -> Option<PathBuf> {
    [
        root.join("server_local/iniciar_servidor.bat"),
        instance(root).join("iniciar_servidor_pruebas.bat"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}
fn server(root: &Path, log: Log<'_>) -> Result<()> {
    let script =
        server_script(root).context("Esta instancia no tiene servidor local configurado.")?;
    let parent = script.parent().unwrap();
    ordinary(parent)?;
    ordinary(&script)?;
    if parent == root.join("server_local") {
        let source = instance(root).join("mods");
        let mf = read_manifest(root);
        let client = if dev(root) {
            jars(&root.join("client_mods"))?
        } else {
            vec![]
        };
        let mut tx = Transaction::new(parent)?;
        let mut expected = BTreeSet::new();
        for file in jars(&source)? {
            if is_client(&file, &mf.mods) || client.contains(&file) {
                continue;
            }
            let rel = Path::new("mods").join(&file);
            expected.insert(key(&rel));
            tx.stage(&rel, Some(&source.join(file)), None)?;
        }
        for file in jars(&parent.join("mods"))? {
            let rel = Path::new("mods").join(&file);
            let id = key(&rel);
            if is_client(&file, &mf.mods)
                || client.contains(&file)
                || (!expected.is_empty()
                    && tx.state.managed.contains_key(&id)
                    && !expected.contains(&id))
            {
                tx.stage(&rel, None, None)?;
            }
        }
        tx.save_state()?;
        tx.apply(log)?;
    }
    // Only constant batch names are passed to cmd, never user-supplied text.
    let cmd = PathBuf::from(env::var_os("SystemRoot").context("Falta SystemRoot")?)
        .join("System32/cmd.exe");
    Command::new(cmd)
        .args(["/D", "/C"])
        .arg(script.file_name().unwrap())
        .current_dir(parent)
        .creation_flags(0x10)
        .spawn()
        .context("No se pudo abrir el servidor local")?;
    log("ok", "Se abrió la consola del servidor local.");
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let git=env::split_paths(&path).filter(|p|p.is_absolute()).map(|p|p.join("git.exe"))
        .find(|p|p.is_file()).context("Se encontró .git pero no Git en PATH. Instala Git para Windows o selecciona la carpeta de juego.")?;
    let out = Command::new(git)
        .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=NUL"])
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .creation_flags(0x08000000)
        .output()?;
    // Git errors can contain a URL with the repository owner's credentials.
    ensure!(
        out.status.success(),
        "Git no pudo ejecutar «{}». Revisa el repositorio, el acceso a origin y la rama local.",
        args[0]
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
#[derive(Default)]
struct Revision {
    branch: String,
    local: String,
    remote: String,
    ahead: u64,
    behind: u64,
    dirty: bool,
}
fn revision(root: &Path) -> Result<Revision> {
    let mut rev = Revision {
        branch: git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?,
        local: git(root, &["rev-parse", "--short", "HEAD"])?,
        dirty: !git(root, &["status", "--porcelain"])?.is_empty(),
        ..Revision::default()
    };
    let target = format!("refs/remotes/origin/{}", rev.branch);
    if let Ok(remote) = git(root, &["rev-parse", "--verify", "--short", &target]) {
        rev.remote = remote;
        let count = git(
            root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("HEAD...{target}"),
            ],
        )?;
        if let Some((a, b)) = count.split_once(char::is_whitespace) {
            rev.ahead = a.trim().parse()?;
            rev.behind = b.trim().parse()?;
        }
    }
    Ok(rev)
}
fn fetch(root: &Path) -> Result<()> {
    let url = git(root, &["remote", "get-url", "origin"])?.to_ascii_lowercase();
    let remote = url.trim_end_matches('/').trim_end_matches(".git");
    ensure!(
        [
            "https://github.com/",
            "git@github.com:",
            "ssh://git@github.com/"
        ]
        .iter()
        .any(|prefix| remote.strip_prefix(prefix) == Some(&REPO.to_ascii_lowercase())),
        "El remoto origin no apunta a {REPO}. Selecciona el repositorio correcto."
    );
    git(root, &["fetch", "--no-recurse-submodules", "origin"])?;
    Ok(())
}
fn local_sync(root: &Path, log: Log<'_>, ask: Ask<'_>) -> Result<()> {
    log("info", "Consultando origin…");
    fetch(root)?;
    let rev = revision(root)?;
    if rev.behind > 0 {
        if rev.dirty || rev.ahead > 0 {
            log(
                "warn",
                "Hay cambios locales. Se usará la copia actual sin hacer pull.",
            );
        } else {
            git(
                root,
                &[
                    "pull",
                    "--ff-only",
                    "--no-recurse-submodules",
                    "origin",
                    &rev.branch,
                ],
            )?;
            log("ok", "Repositorio actualizado.");
        }
    }
    if dev(root) {
        let sha = git(root, &["rev-parse", "--short", "HEAD"])?;
        sync_source(root, &instance(root), &sha, log, ask)?;
    }
    Ok(())
}
fn status(root: &Path, token: &str, check: bool, log: Log<'_>) -> Result<Value> {
    let inst = instance(root);
    ordinary(&inst)?;
    let local = root.join(".git").exists();
    let mut mf = read_manifest(root);
    let state: State = read_json(&inst.join(STATE)).unwrap_or_default();
    let mut rev = Revision {
        branch: BRANCH.into(),
        local: state.commit.clone(),
        ..Revision::default()
    };
    let mut expected = vec![];
    let mut check_error = None;
    if local {
        if check {
            check_error = fetch(root).err().map(|e| e.to_string());
        }
        match revision(root) {
            Ok(v) => rev = v,
            Err(e) => log("warn", &e.to_string()),
        }
        if dev(root) {
            expected = repo_mods(root, check)?
        }
    } else if check && !token.is_empty() {
        let query = (|| -> Result<()> {
            let c = http_timeout(10)?;
            let sha = latest(&c, token)?;
            rev.remote = sha[..7].to_string();
            if rev.local != rev.remote
                || (!state.source_commit.is_empty() && state.source_commit != sha)
            {
                rev.behind = 1;
            }
            expected = match synced_mods(&inst, &state, &sha) {
                Some(mods) => mods,
                None => remote_mods(&c, token, &sha)?,
            };
            Ok(())
        })();
        check_error = query.err().map(|e| e.to_string());
    } else if check {
        log(
            "warn",
            "Conecta GitHub para consultar la última versión. Se verificará el manifiesto local.",
        );
    }
    if let Some(err) = &check_error {
        rev.remote.clear();
        rev.behind = 0;
        log(
            "warn",
            &format!("{err} Solo se comprobarán los archivos locales."),
        );
    }
    if !expected.is_empty() {
        for m in &mut expected {
            if let Some(old) = mf.mods.iter().find(|x| {
                x.file == m.file && x.size == m.size && (m.sha1.is_empty() || m.sha1 == x.sha1)
            }) {
                m.url.clone_from(&old.url);
                if m.sha1.is_empty() && rev.behind == 0 {
                    m.sha1.clone_from(&old.sha1)
                }
            }
            if is_client(&m.file, &mf.mods) {
                m.side = "client".into()
            }
        }
        mf.mods = expected;
    }
    let folder = inst.join("mods");
    let installed: BTreeMap<_, _> = jars(&folder)?
        .into_iter()
        .map(|s| (s.to_ascii_lowercase(), s))
        .collect();
    let local_sizes: BTreeMap<_, _> = installed
        .iter()
        .filter_map(|(key, file)| folder.join(file).metadata().ok().map(|m| (key, m.len())))
        .collect();
    let extras: Vec<_> = installed
        .values()
        .filter(|f| !mf.mods.iter().any(|m| m.file.eq_ignore_ascii_case(f)))
        .collect();
    let mut mods = vec![];
    let mut missing = vec![];
    for m in &mf.mods {
        let mut entry = serde_json::to_value(m)?;
        let mut ok = false;
        if let Some(name) = installed.get(&m.file.to_ascii_lowercase()) {
            let path = folder.join(name);
            let unmanaged = !state.updated_at.is_empty()
                && !state
                    .managed
                    .contains_key(&key(&Path::new("mods").join(name)));
            ok = matches_mod(&path, m, check || unmanaged)?;
            if !ok {
                entry["mismatch"] = json!(true);
            }
        }
        entry["installed"] = json!(ok);
        if !ok {
            missing.push(entry.clone());
        }
        mods.push(entry);
    }
    if check {
        if rev.behind > 0 {
            log(
                "warn",
                &format!("Actualización disponible · {}", rev.remote),
            )
        } else if !rev.remote.is_empty() {
            log("ok", "La versión local está al día.")
        }
        if missing.is_empty() {
            log("ok", &format!("{} mods verificados.", mods.len()))
        } else {
            log(
                "warn",
                &format!("Hay {} mods ausentes o diferentes.", missing.len()),
            )
        }
    }
    Ok(json!({
        "instanceDir": inst, "branch": rev.branch, "commit":rev.local, "remoteCommit":rev.remote,
        "behind": rev.behind, "ahead":rev.ahead,"dirty":rev.dirty, "usingGit":local,
        "hasLocalServer":server_script(root).is_some(), "mcVersion":mf.mc_version, "neoforge":mf.neoforge,
        "manifestCount":mods.len(), "clientModsCount":installed.len(), "missingClientMods":missing,
        "mods":mods,"extras":extras,"localSizes":local_sizes,"checkError":check_error,
    }))
}
pub fn run(action: &str, root: &Path, token: &str, log: Log<'_>) -> Result<Value> {
    reviewed(action, root, token, log, &|_| {
        bail!("Revisa los mods antes de sincronizar.")
    })
}
pub fn reviewed(
    action: &str,
    root: &Path,
    token: &str,
    log: Log<'_>,
    ask: Ask<'_>,
) -> Result<Value> {
    ensure!(
        root.is_absolute() && root.parent().is_some(),
        "Elige una carpeta de instancia."
    );
    ordinary(root)?;
    if action == "sync" {
        crate::storage::discard_downloads(root);
    }
    match action {
        "status" | "check" => (),
        "sync" => {
            if root.join(".git").exists() {
                local_sync(root, log, ask)?
            } else {
                remote_sync(root, token, log, ask)?
            }
        }
        "rebuild" => rebuild(root, log)?,
        "server" => server(root, log)?,
        "before_play" => {
            if dev(root) && root.join("kubejs").exists() {
                let mut tx = Transaction::new(&instance(root))?;
                sync_tree(&mut tx, root, "kubejs")?;
                tx.save_state()?;
                tx.apply(log)?;
                log("ok", "Scripts de KubeJS sincronizados.");
            }
            return Ok(Value::Null);
        }
        _ => bail!("Acción de pack desconocida."),
    }
    let mut result = status(root, token, action == "check", log)?;
    if action == "sync" && !root.join(".git").exists() {
        result["remoteCommit"] = result["commit"].clone();
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remove_only_one_mod_with_backup() {
        let dir = sandbox();
        let root = dir.path();
        put(root, "mods/example.jar", "example");
        put(root, "mods/other.jar", "other");
        let mut state = State::default();
        state.managed.insert(
            "mods/example.jar".into(),
            hash(&root.join("mods/example.jar")).unwrap(),
        );
        fs::write(root.join(STATE), serde_json::to_vec(&state).unwrap()).unwrap();
        for bad in [
            "../example.jar",
            "mods/other.jar",
            "x:bad.jar",
            "config.json",
            "absent.jar",
        ] {
            assert!(remove_mod(root, bad, &quiet).is_err());
        }
        remove_mod(root, "example.jar", &quiet).unwrap();
        assert!(!root.join("mods/example.jar").exists());
        assert_eq!(fs::read(root.join("mods/other.jar")).unwrap(), b"other");
        let backup = fs::read_dir(root.join(".levelup-respaldo"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(backup.join("mods/example.jar")).unwrap(),
            b"example"
        );
        remove_mod(root, "other.jar", &quiet).unwrap();
        assert!(jars(&root.join("mods")).unwrap().is_empty());
    }

    fn quiet(_: &str, _: &str) {}
    fn sandbox() -> TempDir {
        tempfile::tempdir_in(env::temp_dir()).unwrap()
    }
    fn put(dir: &Path, path: &str, body: &str) {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    #[test]
    fn github_blob_verifies_same_length_jar_and_client_override() {
        let root = sandbox();
        let path = root.path().join("example.jar");
        put(root.path(), "example.jar", "hello\n");
        let mut tree = json!({"tree":[
            {"type":"blob","path":"client_mods/example.jar","size":6,
             "sha":"ce013625030ba8dba906f756967f9e9ca394464a"},
            {"type":"blob","path":"mods/example.jar","size":6,
             "sha":"0000000000000000000000000000000000000000"}
        ]});
        let mods = parse_remote_mods(&tree).unwrap();
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].side, "client");
        assert!(matches_mod(&path, &mods[0], true).unwrap());
        put(root.path(), "example.jar", "world\n");
        assert!(!matches_mod(&path, &mods[0], true).unwrap());
        tree["tree"][0]["sha"] = json!("invalid");
        assert!(parse_remote_mods(&tree).is_err());
        assert!(parse_remote_mods(&json!({"tree":[], "truncated":true})).is_err());
    }

    #[test]
    fn downloaded_jar_moves_once_and_cache_requires_exact_version() {
        let dir = sandbox();
        let dest = dir.path();
        let tmp = tempfile::tempdir_in(dest).unwrap();
        let pack = tmp.path().join("pack");
        let sha = "abc1234567890123456789012345678901234567";
        put(&pack, "mods/main.jar", "contents");
        sync_pack(&pack, dest, sha, &quiet, &|_| Ok(vec![]), Some(&tmp)).unwrap();
        assert!(!pack.join("mods/main.jar").exists());
        assert_eq!(fs::read(dest.join("mods/main.jar")).unwrap(), b"contents");
        let state: State = read_json(&dest.join(STATE)).unwrap();
        assert_eq!(state.commit, "abc1234");
        assert_eq!(synced_mods(dest, &state, sha).unwrap().len(), 1);
        assert!(synced_mods(dest, &state, "abc1234567890123456789012345678901234568").is_none());
        put(dest, MANIFEST, BUNDLED);
        assert!(synced_mods(dest, &state, sha).is_none());
    }

    #[test]
    fn portable_status_offline() {
        let t = sandbox();
        let result = run("status", t.path(), "", &quiet).unwrap();
        assert_eq!(result["manifestCount"], 66);
        assert_eq!(result["missingClientMods"].as_array().unwrap().len(), 66);
        assert_eq!(result["mcVersion"], "1.21.1");
        assert_eq!(result["neoforge"], "21.1.268");
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 0);
    }
    #[test]
    fn archive_uses_only_safe_pack_entries() {
        for path in [
            "abc/mods/../save",
            "abc/config/../evil",
            "abc/config/NUL.ini",
            "h/mods/x:secret",
            "h/kubejs/dir. /a",
            "h/mods/a\\..\\bad",
            "/mods/a.jar",
        ] {
            assert!(archive_entry(path).is_err(), "{path}");
        }
        assert!(archive_entry("h/mods/a.jar").unwrap().is_some());
        assert!(archive_entry("h/config/sub/test.json").unwrap().is_some());
        assert!(archive_entry("h/kubejs/logs/out").unwrap().is_none());
        assert!(archive_entry("h/saves/world.dat").unwrap().is_none());
    }
    #[test]
    fn zip_only_extracts_pack_data() {
        use zip::write::SimpleFileOptions;
        let t = sandbox();
        let archive = t.path().join("pack.zip");
        let dest = t.path().join("stage");
        {
            let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
            for name in [
                "mods/base.jar",
                "client_mods/visual.jar",
                "config/test.json",
                "saves/world.dat",
                "launcher/mods-manifest.json",
                "server_local/run.bat",
                "kubejs/local/private.txt",
            ] {
                zip.start_file(
                    format!("HadoGG-levelup-1234/{name}"),
                    SimpleFileOptions::default(),
                )
                .unwrap();
                zip.write_all(b"test").unwrap();
            }
            zip.finish().unwrap();
        }
        unpack(&archive, &dest).unwrap();
        assert_eq!(tree(&dest, false).unwrap().len(), 4);
        assert_eq!(repo_mods(&dest, true).unwrap().len(), 2);
        assert!(dest.join("launcher/mods-manifest.json").is_file());
        assert!(!dest.join("saves/world.dat").exists());
        assert!(!dest.join("server_local/run.bat").exists());
    }
    #[test]
    fn sync_merges_client_scripts_and_preserves_user_files() {
        let t = sandbox();
        let root = t.path();
        let dest = root.join("cliente");
        put(root, ".git/HEAD", "stub");
        put(root, "mods/main.jar", "good");
        put(root, "client_mods/visual.jar", "graphics");
        put(root, "config/new.toml", "new");
        put(root, "kubejs/server_scripts/new.js", "new");
        put(root, "kubejs/local/keep", "source");
        put(&dest, "mods/main.jar", "evil");
        put(&dest, "mods/custom.jar", "keep");
        put(&dest, "kubejs/local/keep", "local");
        put(&dest, "kubejs/server_scripts/old.js", "old");
        put(&dest, "config/custom.toml", "user");
        assert_eq!(instance(root), dest);
        sync_source(root, &dest, "1234567", &quiet, &|_| Ok(vec![])).unwrap();
        assert_eq!(fs::read(root.join("mods/main.jar")).unwrap(), b"good");
        assert_eq!(fs::read(dest.join("mods/main.jar")).unwrap(), b"good");
        assert!(dest.join("mods/visual.jar").is_file());
        assert!(!dest.join("mods/custom.jar").exists());
        assert!(dest.join("config/custom.toml").is_file());
        assert_eq!(fs::read(dest.join("kubejs/local/keep")).unwrap(), b"local");
        assert!(!dest.join("kubejs/server_scripts/old.js").exists());
        assert_eq!(
            tree(&dest.join(".levelup-respaldo"), false).unwrap().len(),
            3
        );
        let result = run("check", &dest, "", &quiet).unwrap();
        assert_eq!(result["mods"][1]["side"], "client");
        assert_eq!(result["missingClientMods"], json!([]));
        put(&dest, "mods/main.jar", "fake");
        assert_eq!(
            run("check", &dest, "", &quiet).unwrap()["missingClientMods"][0]["mismatch"],
            true
        );
    }
    #[test]
    fn review_preserves_selected_and_cancels_cleanly() {
        let temp = sandbox();
        let root = temp.path();
        let dst = root.join("cliente");
        put(root, "mods/a.jar", "repo");
        put(root, "mods/b.jar", "nuevo");
        put(&dst, "mods/a.jar", "viej");
        put(&dst, "mods/c.jar", "extra");
        put(&dst, "mods/d.jar", "otro");
        assert!(sync_source(root, &dst, "abc", &quiet, &|_| bail!("cancelado")).is_err());
        assert!(!dst.join("mods/b.jar").exists());
        assert_eq!(fs::read(dst.join("mods/a.jar")).unwrap(), b"viej");
        sync_source(root, &dst, "abc", &quiet, &|files| {
            assert_eq!(files.len(), 3);
            assert!(files
                .iter()
                .any(|x| x["different"] == true && x["file"] == "a.jar"));
            Ok(vec!["a.jar".into(), "c.jar".into()])
        })
        .unwrap();
        assert_eq!(fs::read(dst.join("mods/a.jar")).unwrap(), b"viej");
        assert!(dst.join("mods/b.jar").is_file());
        assert!(dst.join("mods/c.jar").is_file());
        assert!(!dst.join("mods/d.jar").exists());
        assert_eq!(
            tree(&dst.join(".levelup-respaldo"), false).unwrap().len(),
            1
        );
        assert_eq!(
            run("check", &dst, "", &quiet).unwrap()["extras"],
            json!(["c.jar"])
        );
        assert!(!fs::read_dir(&dst)
            .unwrap()
            .flatten()
            .any(|e| e.path().is_dir()
                && e.file_name().to_string_lossy().starts_with(".levelup-")
                && e.file_name() != ".levelup-respaldo"));
    }
    #[test]
    fn failed_install_restores_preexisting_files() {
        let t = sandbox();
        let root = t.path();
        put(root, "mods/original.jar", "original");
        put(root, "pack.jar", "pack");
        let mut tx = Transaction::new(root).unwrap();
        tx.stage(
            Path::new("mods/original.jar"),
            Some(&root.join("pack.jar")),
            None,
        )
        .unwrap();
        tx.stage(
            Path::new("mods/new.jar"),
            Some(&root.join("pack.jar")),
            None,
        )
        .unwrap();
        fs::remove_file(tx.changes[1].staged.as_ref().unwrap()).unwrap();
        assert!(tx.apply(&quiet).is_err());
        assert_eq!(
            fs::read(root.join("mods/original.jar")).unwrap(),
            b"original"
        );
        assert!(!root.join("mods/new.jar").exists());
    }
    #[test]
    fn concurrent_edit_not_overwritten() {
        let t = sandbox();
        let root = t.path();
        put(root, "config/game.toml", "old");
        put(root, "new.toml", "pack");
        let mut tx = Transaction::new(root).unwrap();
        tx.stage(
            Path::new("config/game.toml"),
            Some(&root.join("new.toml")),
            None,
        )
        .unwrap();
        put(root, "config/game.toml", "user");
        assert!(tx.apply(&quiet).is_err());
        assert_eq!(fs::read(root.join("config/game.toml")).unwrap(), b"user");
    }
    #[test]
    fn empty_repo_refused() {
        let t = sandbox();
        let dest = t.path().join("inst");
        put(&dest, "mods/mine.jar", "keep");
        assert!(sync_source(t.path(), &dest, "123", &quiet, &|_| Ok(vec![])).is_err());
        assert!(dest.join("mods/mine.jar").exists());
    }
}
