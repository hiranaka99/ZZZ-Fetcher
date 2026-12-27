//! File destinations must be distinct before the first append or create.
use std::path::{Path, PathBuf};

pub fn validate(out: &Path, log: &Path, recording: Option<&Path>) -> Result<(), String> {
    if paths_match(out, log) {
        return Err("Export and log must use different files.".into());
    }
    if let Some(recording) = recording {
        validate_recording(recording, out, log)?;
    }
    Ok(())
}

pub fn validate_recording(recording: &Path, out: &Path, log: &Path) -> Result<(), String> {
    if paths_match(recording, out) || paths_match(recording, log) {
        return Err("Choose a recording name different from the export and log.".into());
    }
    Ok(())
}

// The files may not exist yet. Resolve the parent separately so relative paths,
// directory links and a bare filename compare against the same directory.
fn normalized(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    path.canonicalize()
        .or_else(|_| {
            let parent = path.parent().unwrap_or(Path::new(".")).canonicalize()?;
            Ok::<_, std::io::Error>(parent.join(path.file_name().unwrap_or_default()))
        })
        .unwrap_or(path)
}

fn paths_match(left: &Path, right: &Path) -> bool {
    if left == right || same_file::is_same_file(left, right).unwrap_or(false) {
        return true;
    }
    let left = normalized(left);
    let right = normalized(right);
    match (left.to_str(), right.to_str()) {
        (Some(a), Some(b)) => a
            .chars()
            .flat_map(char::to_uppercase)
            .eq(b.chars().flat_map(char::to_uppercase)),
        _ => left
            .as_os_str()
            .as_encoded_bytes()
            .eq_ignore_ascii_case(right.as_os_str().as_encoded_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_all_pairs_before_files_exist() {
        let out = Path::new("zzz-destination-test.json");
        let alias = std::env::current_dir()
            .unwrap()
            .join("./ZZZ-destination-test.json");
        let other = Path::new("other.log");
        assert!(validate(out, &alias, None).is_err());
        assert!(validate(out, other, Some(&alias)).is_err());
        assert!(validate(other, out, Some(&alias)).is_err());
        assert!(validate(Path::new("Ö.json"), Path::new("ö.json"), None).is_err());
        assert!(validate(out, other, Some(Path::new("recording.jsonl"))).is_ok());
    }

    #[test]
    fn recognizes_existing_aliases_and_parent_components() {
        let dir = std::env::temp_dir().join(format!("zzz-destinations-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(dir.join("nested")).unwrap();
        let out = dir.join("export.json");
        let alias = dir.join("nested/../export.json");
        assert!(validate(&out, &alias, None).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("nested"), dir.join("alias")).unwrap();
            assert!(validate(&dir.join("nested/file"), &dir.join("alias/file"), None).is_err());
        }
        std::fs::write(&out, "previous").unwrap();
        assert!(validate(&out, &alias, None).is_err());
        let link = dir.join("other.log");
        std::fs::hard_link(&out, &link).unwrap();
        assert!(validate(&out, &link, None).is_err());
        let other = dir.join("other.json");
        assert!(validate(&out, &other, Some(&link)).is_err());
        assert!(validate(&other, &out, Some(&link)).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
