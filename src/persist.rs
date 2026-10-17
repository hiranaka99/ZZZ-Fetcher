//! Replace exports only after a complete, durable write in the same directory.
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn save_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
    replace(path, |file| {
        serde_json::to_writer_pretty(file, value).map_err(io::Error::other)
    })
}

fn replace(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "output needs a filename"))?;
    let (temporary, mut file) = loop {
        let mut temp_name = name.to_os_string();
        temp_name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let temp_path = parent.join(temp_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (Temporary(temp_path), file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    write(&mut file)?;
    file.flush()?;
    file.sync_all()?;
    drop(file);
    // Same-directory rename replaces an existing file on Windows and Unix.
    std::fs::rename(&temporary.0, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_write_preserves_previous_export_and_removes_temporary() {
        let dir = std::env::temp_dir().join(format!("zzz-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("export.json");
        std::fs::write(&path, "previous").unwrap();
        let error = replace(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("simulated disk failure"))
        });
        assert!(error.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "previous");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        save_json(&path, &vec![1, 2]).unwrap();
        assert_eq!(
            serde_json::from_slice::<Vec<u32>>(&std::fs::read(&path).unwrap()).unwrap(),
            vec![1, 2]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
