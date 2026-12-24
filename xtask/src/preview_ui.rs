use crate::{Result, cargo_bin, cargo_target_dir};
use clap::Args as ClapArgs;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;
use std::process::Command;

#[derive(ClapArgs)]
pub struct Args {
    /// Reuse an existing ui-review debug binary instead of rebuilding
    #[arg(long)]
    no_build: bool,
    /// Pass --offline to cargo build
    #[arg(long)]
    offline: bool,
}

struct PreviewCase {
    name: &'static str,
    state: &'static str,
    size: &'static str,
    zoom: &'static str,
}

const CASES: &[PreviewCase] = &[
    PreviewCase {
        name: "desktop-first-run",
        state: "first-run",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-idle",
        state: "idle",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-login",
        state: "login",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-capturing",
        state: "capturing",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-arriving",
        state: "arriving",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-success",
        state: "success",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-partial",
        state: "partial",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-error",
        state: "error",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "narrow-capturing",
        state: "capturing",
        size: "920x680",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-first-run",
        state: "first-run",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-idle",
        state: "idle",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-capturing",
        state: "capturing",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-success",
        state: "notes",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-settings",
        state: "settings",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-error",
        state: "error",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-unknown-items",
        state: "unknown-items",
        size: "1120x760",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-unknown-items",
        state: "unknown-items-playing",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "compact-unknown-items-stopped",
        state: "unknown-items-stopped",
        size: "760x640",
        zoom: "1",
    },
    PreviewCase {
        name: "desktop-zoom",
        state: "long-path",
        size: "1120x760",
        zoom: "1.5",
    },
];

pub fn run(root: &Path, args: Args) -> Result {
    if !args.no_build {
        let mut cmd = Command::new(cargo_bin());
        cmd.args(["build", "--locked", "--features", "ui-review"])
            .current_dir(root);
        if args.offline {
            cmd.arg("--offline");
        }
        let status = cmd
            .status()
            .map_err(|err| format!("failed to run cargo build: {err}"))?;
        if !status.success() {
            return Err("UI preview build failed.".to_owned());
        }
    }

    let target_dir = cargo_target_dir(root)?;
    let bin = target_dir
        .join("debug")
        .join(format!("zzz-fetcher{}", std::env::consts::EXE_SUFFIX));
    let review_root = root.join(".impeccable").join("review").join("usability");
    fs::create_dir_all(&review_root)
        .map_err(|err| format!("failed to create {}: {err}", review_root.display()))?;

    for case in CASES {
        let ppm = review_root.join(format!("{}.ppm", case.name));
        let png = review_root.join(format!("{}.png", case.name));

        let mut cmd = Command::new(&bin);
        cmd.arg("--gui")
            .current_dir(root)
            .env("__COMPAT_LAYER", "RunAsInvoker")
            .env("ZZZ_FETCHER_REVIEW_IMAGE", &ppm)
            .env("ZZZ_FETCHER_REVIEW_STATE", case.state)
            .env("ZZZ_FETCHER_REVIEW_SIZE", case.size)
            .env("ZZZ_FETCHER_REVIEW_ZOOM", case.zoom);

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let status = cmd
            .status()
            .map_err(|err| format!("failed to start UI preview {}: {err}", case.name))?;
        if !status.success() {
            return Err(format!("UI preview failed: {}", case.name));
        }

        convert_ppm_to_png(&ppm, &png)
            .map_err(|err| format!("Preview conversion failed ({}): {err}", case.name))?;
        fs::remove_file(&ppm)
            .map_err(|err| format!("failed to remove temporary PPM {}: {err}", ppm.display()))?;
    }

    println!("Native renderer previews: {}", review_root.display());
    Ok(())
}

fn convert_ppm_to_png(ppm_path: &Path, png_path: &Path) -> Result {
    let bytes = fs::read(ppm_path).map_err(|err| format!("read PPM failed: {err}"))?;
    let (width, height, rgb) = parse_p6_ppm(&bytes)?;

    let file = File::create(png_path).map_err(|err| format!("create PNG failed: {err}"))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|err| format!("PNG header failed: {err}"))?;
    writer
        .write_image_data(rgb)
        .map_err(|err| format!("PNG write failed: {err}"))?;
    Ok(())
}

fn parse_p6_ppm(data: &[u8]) -> Result<(u32, u32, &[u8])> {
    let mut idx = 0usize;
    let mut tokens = Vec::with_capacity(4);
    while tokens.len() < 4 {
        while idx < data.len() && data[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= data.len() {
            return Err("truncated PPM header".to_owned());
        }
        if data[idx] == b'#' {
            while idx < data.len() && data[idx] != b'\n' {
                idx += 1;
            }
            continue;
        }
        let start = idx;
        while idx < data.len() && !data[idx].is_ascii_whitespace() {
            idx += 1;
        }
        let token = std::str::from_utf8(&data[start..idx])
            .map_err(|_| "non-UTF8 PPM header token".to_owned())?;
        tokens.push(token);
    }
    if tokens[0] != "P6" {
        return Err(format!("expected P6 PPM magic, got {}", tokens[0]));
    }
    let width: u32 = tokens[1]
        .parse()
        .map_err(|_| format!("invalid PPM width: {}", tokens[1]))?;
    let height: u32 = tokens[2]
        .parse()
        .map_err(|_| format!("invalid PPM height: {}", tokens[2]))?;
    let maxval: u32 = tokens[3]
        .parse()
        .map_err(|_| format!("invalid PPM maxval: {}", tokens[3]))?;
    if maxval != 255 {
        return Err(format!("unsupported PPM maxval: {maxval}"));
    }
    if idx >= data.len() || !data[idx].is_ascii_whitespace() {
        return Err("missing whitespace separator after PPM header".to_owned());
    }
    // Exactly one whitespace byte separates maxval from raw RGB pixel bytes.
    idx += 1;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| "PPM dimensions overflow".to_owned())?;
    let pixels = &data[idx..];
    if pixels.len() != expected {
        return Err(format!(
            "PPM pixel byte length mismatch: expected {expected}, got {}",
            pixels.len()
        ));
    }
    Ok((width, height, pixels))
}

#[cfg(test)]
mod tests {
    use super::parse_p6_ppm;

    #[test]
    fn parses_valid_p6_ppm() {
        let raw = b"P6\n2 1\n255\n\x01\x02\x03\x04\x05\x06";
        let (w, h, rgb) = parse_p6_ppm(raw).expect("valid P6 PPM");
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgb, &[1, 2, 3, 4, 5, 6]);
    }
}
