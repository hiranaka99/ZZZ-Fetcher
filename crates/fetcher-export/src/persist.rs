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
        let mut writer = io::BufWriter::new(file);
        write_json(&mut writer, value)?;
        writer.flush()
    })
}

fn write_json(writer: impl Write, value: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer_pretty(writer, value).map_err(io::Error::from)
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

/// Keep a synced sibling copy without overwriting earlier copies.
pub fn keep_previous(path: &Path, label: &str) -> io::Result<Option<PathBuf>> {
    let mut old = match File::open(path) {
        Ok(file) => file,
        // Moved away during the capture, so nothing is replaced.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    for number in 1_u32.. {
        let suffix = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let copy = path.with_file_name(format!("{stem}-{label}{suffix}.json"));
        match File::create_new(&copy) {
            Ok(mut file) => {
                let copied = io::copy(&mut old, &mut file).and_then(|_| file.sync_all());
                drop(file);
                if let Err(error) = copied {
                    let _ = std::fs::remove_file(&copy);
                    return Err(error);
                }
                return Ok(Some(copy));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!("a free number exists")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_disk_preserves_previous_export_and_removes_temporary() {
        struct FullDisk<'a>(&'a mut File);
        impl Write for FullDisk<'_> {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if self.0.metadata()?.len() > 0 {
                    return Err(io::ErrorKind::StorageFull.into());
                }
                self.0.write(data)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let dir = std::env::temp_dir().join(format!("zzz-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("export.json");
        std::fs::write(&path, "previous").unwrap();
        let error = replace(&path, |file| write_json(FullDisk(file), &vec![1, 2]));
        assert_eq!(error.unwrap_err().kind(), io::ErrorKind::StorageFull);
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
