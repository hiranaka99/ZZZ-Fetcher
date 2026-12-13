mod build;
mod check;
mod check_live_contract;
mod check_optimizer;
mod generate_fixture;
mod generate_icon;
mod preview_ui;
mod update_assets;

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub type Result<T = ()> = std::result::Result<T, String>;

#[derive(Parser)]
#[command(
    name = "xtask",
    about = "Build, check, asset, fixture, icon, preview, and optimizer checks for ZZZ-Fetcher"
)]
struct Cli {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Build the release executable and copy it to the project root as ZZZ-Fetcher.exe
    Build,
    /// Run formatting, strict Clippy, and workspace tests (matching CI)
    Check(check::Args),
    /// Render developer-only native UI previews into .impeccable/review/usability
    PreviewUi(preview_ui::Args),
    /// Reproduce pinned assets from upstream sources or validate them offline
    UpdateAssets(update_assets::Args),
    /// Generate or verify the synthetic reference capture fixture
    GenerateFixture(generate_fixture::Args),
    /// Render resources/app-icon.svg to PNG, multi-resolution ICO, and provenance metadata
    GenerateIcon,
    /// Import a synthetic export in a headless browser and verify Zenless Optimizer storage
    CheckOptimizer(check_optimizer::Args),
    /// Verify the Live Import v1 WebSocket schema, docs, and synthetic scenario examples
    CheckLiveContract,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = repo_root();
    let outcome = match cli.command {
        Task::Build => build::run(&root),
        Task::Check(args) => check::run(&root, args),
        Task::PreviewUi(args) => preview_ui::run(&root, args),
        Task::UpdateAssets(args) => update_assets::run(&root, args),
        Task::GenerateFixture(args) => generate_fixture::run(&root, args),
        Task::GenerateIcon => generate_icon::run(&root),
        Task::CheckOptimizer(args) => check_optimizer::run(&root, args),
        Task::CheckLiveContract => check_live_contract::run(&root),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask crate lives inside the repository root")
        .to_path_buf()
}

pub fn cargo_bin() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())
}

pub fn cargo_target_dir(root: &Path) -> Result<PathBuf> {
    let output = Command::new(cargo_bin())
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--offline",
        ])
        .current_dir(root)
        .output()
        .map_err(|err| format!("failed to run cargo metadata: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Could not locate the Cargo build output: {}",
            stderr.trim()
        ));
    }
    #[derive(serde::Deserialize)]
    struct Metadata {
        target_directory: PathBuf,
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("invalid cargo metadata JSON: {err}"))?;
    Ok(metadata.target_directory)
}
