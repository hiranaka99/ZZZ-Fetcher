use crate::{Result, cargo_bin};
use std::path::Path;
use std::process::Command;

#[derive(clap::Args)]
pub struct Args {
    /// Suppress compiler and passing-test chatter from Cargo.
    #[arg(short, long)]
    pub quiet: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Step {
    label: &'static str,
    args: Vec<&'static str>,
    run_as_invoker: bool,
}

fn steps(quiet: bool) -> Vec<Step> {
    let mut clippy_args = vec![
        "clippy",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--locked",
    ];
    if quiet {
        clippy_args.push("-q");
    }
    clippy_args.extend(["--", "-D", "warnings"]);

    let mut test_args = vec!["test", "--workspace", "--locked"];
    if quiet {
        test_args.push("-q");
    }

    vec![
        Step {
            label: "fmt",
            args: vec!["fmt", "--all", "--check"],
            run_as_invoker: false,
        },
        Step {
            label: "clippy",
            args: clippy_args,
            run_as_invoker: false,
        },
        Step {
            label: "test",
            args: test_args,
            run_as_invoker: true,
        },
    ]
}

pub fn run(root: &Path, args: Args) -> Result {
    for step in steps(args.quiet) {
        let mut command = Command::new(cargo_bin());
        command.args(&step.args).current_dir(root);
        #[cfg(windows)]
        if step.run_as_invoker {
            // Test binaries inherit the app's requireAdministrator manifest from build.rs.
            command.env("__COMPAT_LAYER", "RunAsInvoker");
        }
        let status = command
            .status()
            .map_err(|err| format!("failed to run {} check: {err}", step.label))?;
        if !status.success() {
            return Err(format!(
                "{} check failed (exit code {}).",
                step.label,
                status.code().unwrap_or(-1)
            ));
        }
    }
    println!("All checks passed.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_steps_match_ci_workflow() {
        let workflow = include_str!("../../.github/workflows/check.yml");
        let commands: Vec<_> = workflow
            .lines()
            .filter_map(|line| line.trim().strip_prefix("- run: cargo "))
            .collect();
        let local = steps(false);
        assert_eq!(
            local
                .iter()
                .map(|step| step.args.join(" "))
                .collect::<Vec<_>>(),
            commands
        );
        assert!(workflow.contains("__COMPAT_LAYER: RunAsInvoker"));
        for step in local {
            assert_eq!(step.run_as_invoker, step.label == "test");
        }
    }

    #[test]
    fn quiet_only_adds_a_cargo_flag_to_clippy_and_test() {
        for (normal, mut quiet) in steps(false).into_iter().zip(steps(true)) {
            if normal.label != "fmt" {
                let end = quiet
                    .args
                    .iter()
                    .position(|&arg| arg == "--")
                    .unwrap_or(quiet.args.len());
                assert_eq!(quiet.args.remove(end - 1), "-q");
            }
            assert_eq!(quiet, normal);
        }
    }
}
