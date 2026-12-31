use crate::{pack, *};
use std::os::windows::ffi::OsStrExt;
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
use walkdir::WalkDir;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

pub(crate) fn free_space(root: &Path) -> Option<u64> {
    let path = root.ancestors().find(|p| p.is_dir())?;
    let path = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut free = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

pub(crate) fn require_space(root: &Path, size: u64) -> Result<()> {
    if let Some(free) = free_space(root) {
        ensure!(free >= size,
            "No hay suficiente espacio en la unidad. Faltan al menos {} MiB. Libera espacio en Almacenamiento y vuelve a intentarlo.",
            size.saturating_sub(free).div_ceil(1_048_576));
    }
    Ok(())
}

fn eligible(rel: &Path, age: Duration) -> bool {
    if age.as_secs() < 7 * 86400 || rel.components().count() != 2 {
        return false;
    }
    let file = rel
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    let dated = |v: &str| {
        v.as_bytes().get(0..10).is_some_and(|d| {
            d.iter().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    *c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            })
        })
    };
    (rel.starts_with("logs") && dated(&file) && file.ends_with(".log.gz"))
        || (rel.starts_with("crash-reports")
            && file.strip_prefix("crash-").is_some_and(dated)
            && file.ends_with(".txt"))
}
pub fn inspect(root: &Path, delete: Option<&Value>) -> Result<Value> {
    pack::ordinary(root)?;
    let mut removed = 0u64;
    let mut skipped = 0;
    if let Some(payload) = delete {
        for record in payload["items"]
            .as_array()
            .context("No hay archivos seleccionados.")?
        {
            let rel = Path::new(record["path"].as_str().context("Archivo incorrecto.")?);
            let p = pack::safe_path(root, rel)?;
            let Ok(md) = fs::metadata(&p) else {
                skipped += 1;
                continue;
            };
            let changed = md.modified()?;
            if !md.is_file()
                || !eligible(rel, changed.elapsed().unwrap_or_default())
                || record["size"] != md.len()
                || record["stamp"]
                    != format!(
                        "{:?}",
                        changed.duration_since(UNIX_EPOCH).unwrap_or_default()
                    )
            {
                skipped += 1;
                continue;
            }
            if fs::remove_file(p).is_ok() {
                removed += md.len()
            } else {
                skipped += 1
            }
        }
    }
    let mut groups = BTreeMap::<&str, u64>::new();
    let now = SystemTime::now();
    let mut largest: Vec<(u64, PathBuf)> = Vec::with_capacity(6);
    let mut total = 0u64;
    let mut files = 0;
    let mut items = vec![];
    let mut omitted = 0;
    if root.is_dir() {
        let iter = WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !e.file_type().is_dir() || pack::ordinary(e.path()).is_ok());
        for entry in iter {
            let Ok(e) = entry else {
                omitted += 1;
                continue;
            };
            if !e.file_type().is_file() {
                continue;
            }
            let Ok(md) = e.metadata() else {
                omitted += 1;
                continue;
            };
            use std::os::windows::fs::MetadataExt;
            if md.file_attributes() & 0x400 != 0 {
                omitted += 1;
                continue;
            }
            let rel = e.path().strip_prefix(root)?;
            if md.len() > 0 && (largest.len() < 5 || md.len() > largest[4].0) {
                largest.push((md.len(), rel.to_path_buf()));
                largest.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                largest.truncate(5);
            }
            let group = match rel.iter().next().and_then(|x| x.to_str()).unwrap_or("") {
                "mods" => "Mods",
                "saves" | "world" => "Mundos",
                "resourcepacks" | "shaderpacks" => "Recursos y shaders",
                "screenshots" => "Capturas",
                "config" | "kubejs" | "defaultconfigs" => "Configuración y scripts",
                "logs" | "crash-reports" => "Registros e informes",
                ".levelup-respaldo" | "backups" => "Respaldos",
                "libraries" | "assets" | "versions" => "Minecraft",
                "server_local" => "Servidor local",
                _ => "Otros archivos",
            };
            *groups.entry(group).or_default() += md.len();
            total += md.len();
            files += 1;
            if !rel.starts_with("logs") && !rel.starts_with("crash-reports") {
                continue;
            }
            if let Ok(changed) = md.modified() {
                if eligible(rel, now.duration_since(changed).unwrap_or_default()) {
                    items.push(json!({"path":rel,"size":md.len(),"stamp":format!("{:?}",changed.duration_since(UNIX_EPOCH).unwrap_or_default())}));
                }
            }
        }
    }
    Ok(
        json!({"total":total,"free":free_space(root),"largest":largest,"groups":groups,"files":files,"items":items,"removed":removed,"skipped":skipped,"omitted":omitted,"root":root}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage_only_removes_reviewed_old_logs() {
        let d = tempfile::tempdir_in(std::env::temp_dir()).unwrap();
        let root = d.path();
        for file in [
            "logs/2024-01-03-1.log.gz",
            "logs/latest.log",
            "crash-reports/crash-2024-02-03-client.txt",
            "mods/custom.jar",
            "saves/map/data.dat",
            ".levelup-respaldo/logs/2024-01-03-1.log.gz",
        ] {
            let p = root.join(file);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"123").unwrap();
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(9 * 86400))
                .unwrap();
        }
        fs::write(root.join("logs/2025-03-08-2.log.gz"), b"abc").unwrap();
        let mut s = inspect(root, None).unwrap();
        assert_eq!(s["total"], 21);
        assert_eq!(s["largest"].as_array().unwrap().len(), 5);
        assert!(s["free"].is_u64());
        assert!(require_space(root, u64::MAX).is_err());
        assert_eq!(s["items"].as_array().unwrap().len(), 2);
        fs::write(root.join("logs/2024-01-03-1.log.gz"), b"changed").unwrap();
        let mut fake = s["items"][0].clone();
        fake["path"] = json!("mods/custom.jar");
        s["items"].as_array_mut().unwrap().push(fake);
        let after = inspect(root, Some(&s)).unwrap();
        assert_eq!(after["removed"], 3);
        assert_eq!(after["skipped"], 2);
        assert_eq!(after["files"], 6);
        assert!(root.join("mods/custom.jar").exists());
    }
}

pub fn discard_downloads(root: &Path) {
    let Ok(list) = fs::read_dir(root) else { return };
    for entry in list.flatten() {
        let p = entry.path();
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(".levelup-download-")
            || !entry.file_type().is_ok_and(|t| t.is_dir())
            || pack::ordinary(&p).is_err()
        {
            continue;
        }
        let Ok(marker) = pack::safe_path(&p, Path::new(".descarga-levelup")) else {
            continue;
        };
        if marker.metadata().is_ok_and(|m| {
            m.len() == 11
                && m.modified()
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|v| v.as_secs() > 86400)
        }) && fs::read(marker).is_ok_and(|v| v == b"LEVELUP-2.1")
        {
            let _ = fs::remove_dir_all(&p);
        }
    }
}
