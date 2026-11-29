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
        assert_eq!(
            steps(false),
            vec![
                Step {
                    label: "fmt",
                    args: vec!["fmt", "--all", "--check"],
                    run_as_invoker: false,
                },
                Step {
                    label: "clippy",
                    args: vec![
                        "clippy",
                        "--workspace",
                        "--all-targets",
                        "--all-features",
                        "--locked",
                        "--",
                        "-D",
                        "warnings",
                    ],
                    run_as_invoker: false,
                },
                Step {
                    label: "test",
                    args: vec!["test", "--workspace", "--locked"],
                    run_as_invoker: true,
                },
            ]
        );
    }

    #[test]
    fn quiet_flag_passes_q_to_clippy_and_test() {
        let quiet_steps = steps(true);
        assert_eq!(quiet_steps[0].args, ["fmt", "--all", "--check"]);
        assert_eq!(
            quiet_steps[1].args,
            [
                "clippy",
                "--workspace",
                "--all-targets",
                "--all-features",
                "--locked",
                "-q",
                "--",
                "-D",
                "warnings",
            ]
        );
        assert_eq!(
            quiet_steps[2].args,
            ["test", "--workspace", "--locked", "-q"]
        );
    }
}
