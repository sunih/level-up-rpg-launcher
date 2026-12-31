//! Only restore single JARs in launcher-created backup folders. Never replace a live mod.
use crate::*;
use std::{os::windows::ffi::OsStrExt, time::UNIX_EPOCH};
use windows_sys::Win32::Storage::FileSystem::MoveFileW;

const BACKUP: &str = ".levelup-respaldo";

fn batch(s: &str) -> bool {
    s.len() == 25
        && s.bytes().enumerate().all(|(i, c)| {
            if i == 8 || i == 15 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

fn jar(s: &str) -> bool {
    !s.contains(['/', '\\', ':']) && s.len() > 4 && s.to_ascii_lowercase().ends_with(".jar")
}

fn stamp(m: &fs::Metadata) -> Result<String> {
    Ok(m.modified()?
        .duration_since(UNIX_EPOCH)?
        .as_nanos()
        .to_string())
}

pub fn list(base: &Path) -> Result<Value> {
    let dir = pack::safe_path(base, Path::new(BACKUP))?;
    if !dir.exists() {
        return Ok(json!([]));
    }
    let mut records = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let id = e.file_name().to_string_lossy().into_owned();
        if !batch(&id) || !e.file_type()?.is_dir() {
            continue;
        }
        let Ok(folder) = pack::safe_path(base, &Path::new(BACKUP).join(&id).join("mods")) else {
            continue;
        };
        if !folder.is_dir() {
            continue;
        }
        for f in fs::read_dir(folder)? {
            let f = f?;
            let Ok(name) = f.file_name().into_string() else {
                continue;
            };
            if !jar(&name) || !f.file_type()?.is_file() || pack::ordinary(&f.path()).is_err() {
                continue;
            }
            let Ok(live) = pack::safe_path(base, &Path::new("mods").join(&name)) else {
                continue;
            };
            let md = f.metadata()?;
            records.push(json!({"batch":id,"file":name,"size":md.len(),"stamp":stamp(&md)?,"occupied":live.try_exists()?}));
        }
    }
    records.sort_by(|a, b| {
        b["batch"]
            .as_str()
            .cmp(&a["batch"].as_str())
            .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
    });
    Ok(Value::Array(records))
}

pub fn restore(base: &Path, entry: &Value) -> Result<()> {
    let id = entry["batch"].as_str().unwrap_or_default();
    let name = entry["file"].as_str().unwrap_or_default();
    ensure!(batch(id) && jar(name), "El respaldo no es válido.");
    let src = pack::safe_path(base, &Path::new(BACKUP).join(id).join("mods").join(name))?;
    let dst = pack::safe_path(base, &Path::new("mods").join(name))?;
    let md = fs::symlink_metadata(&src).context("Ya no está ese respaldo. Actualiza la lista.")?;
    ensure!(
        md.is_file() && entry["size"] == md.len() && entry["stamp"] == stamp(&md)?,
        "El respaldo cambió. Vuelve a abrir la lista."
    );
    ensure!(
        !dst.try_exists()?,
        "Ya existe un mod con ese nombre. Se conservan ambos archivos."
    );
    fs::create_dir_all(dst.parent().unwrap())?;
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(&src), wide(&dst));
    // MoveFileW also fails if a file appeared after the existence check.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error())
            .context("No se pudo restaurar el mod. Cierra Minecraft y revisa la carpeta.");
    }
    let folder = src.parent().unwrap();
    let _ = fs::remove_dir(folder);
    let _ = fs::remove_dir(folder.parent().unwrap());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_checks_identity_and_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let b = root.join(BACKUP).join("20261230-222650-659993600");
        let src = b.join("mods/ejemplo.jar");
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, b"original").unwrap();
        fs::write(b.join("mods/otro.txt"), b"keep").unwrap();
        let list = list(root).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        let mut fake = list[0].clone();
        fake["file"] = json!("../ejemplo.jar");
        assert!(restore(root, &fake).is_err());
        fake = list[0].clone();
        fake["batch"] = json!("..");
        assert!(restore(root, &fake).is_err());
        fake = list[0].clone();
        fake["size"] = json!(1);
        assert!(restore(root, &fake).is_err());
        fs::create_dir(root.join("mods")).unwrap();
        let live = root.join("mods/ejemplo.jar");
        fs::write(&live, b"edited").unwrap();
        assert!(restore(root, &list[0]).is_err());
        assert_eq!(fs::read(&live).unwrap(), b"edited");
        fs::remove_file(&live).unwrap();
        restore(root, &list[0]).unwrap();
        assert_eq!(fs::read(live).unwrap(), b"original");
        assert!(!src.exists());
        assert!(b.join("mods/otro.txt").exists());
    }
}
