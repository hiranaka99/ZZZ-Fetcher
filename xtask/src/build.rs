use crate::{Result, cargo_bin, cargo_target_dir};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn run(root: &Path) -> Result {
    let status = Command::new(cargo_bin())
        .args(["build", "--release", "--locked"])
        .current_dir(root)
        .status()
        .map_err(|err| format!("failed to run cargo build: {err}"))?;
    if !status.success() {
        return Err(format!(
            "Release build failed (exit code {}).",
            status.code().unwrap_or(-1)
        ));
    }

    let target_dir = cargo_target_dir(root)?;
    let bin_ext = std::env::consts::EXE_SUFFIX;
    let executable = target_dir
        .join("release")
        .join(format!("zzz-fetcher{bin_ext}"));
    let final_name = format!("ZZZ-Fetcher{bin_ext}");
    let destination = root.join(&final_name);

    fs::copy(&executable, &destination).map_err(|err| {
        format!(
            "failed to copy {} to {}: {err}",
            executable.display(),
            destination.display()
        )
    })?;

    // Windows retains existing casing on overwrite; a distinct intermediate name
    // makes the branding change reliable even when upgrading the old binary.
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temporary = root.join(format!(
        ".ZZZ-Fetcher-{}-{stamp:x}{bin_ext}",
        std::process::id()
    ));
    fs::rename(&destination, &temporary)
        .map_err(|err| format!("failed to rename executable to temporary name: {err}"))?;
    fs::rename(&temporary, &destination).map_err(|err| {
        format!(
            "failed to rename executable to {}: {err}",
            destination.display()
        )
    })?;

    println!("Built {}", destination.display());
    Ok(())
}
