use crate::Result;
use serde::Serialize;
use std::fs;
use std::path::Path;

const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
const SOURCE_REL: &str = "resources/app-icon.svg";
const PROVENANCE: &str = "Original ZZZ-Fetcher geometric Z monogram inside a Service Line Blue drive-disc ring with a live amber node on a matte black plate and graphite rail housing, authored as resources/app-icon.svg. No external artwork or font glyphs.";

#[derive(Serialize)]
struct IconMetadata {
    source: &'static str,
    origin: &'static str,
    generator: &'static str,
    sizes: [u32; 9],
}

pub fn run(root: &Path) -> Result {
    let resources = root.join("resources");
    let source = root.join(SOURCE_REL);
    let svg_data =
        fs::read(&source).map_err(|err| format!("failed to read {}: {err}", source.display()))?;

    // Default usvg options leave the font database empty (no system font lookup),
    // matching `skip_system_fonts=True` in the original Python script.
    let tree = resvg::usvg::Tree::from_data(&svg_data, &resvg::usvg::Options::default())
        .map_err(|err| format!("failed to parse {}: {err}", source.display()))?;

    let mut ico_pngs = Vec::with_capacity(SIZES.len());
    let mut main_png = Vec::new();

    for &size in &SIZES {
        let rgba = render_rgba(&tree, size)?;
        let png_bytes = encode_png(size, size, &rgba, None)?;
        if size == *SIZES.last().expect("SIZES is non-empty") {
            main_png = encode_png(
                size,
                size,
                &rgba,
                Some(&[("Source", SOURCE_REL), ("Description", PROVENANCE)]),
            )?;
        }
        ico_pngs.push((size, png_bytes));
    }

    let png_path = resources.join("app-icon.png");
    fs::write(&png_path, &main_png)
        .map_err(|err| format!("failed to write {}: {err}", png_path.display()))?;

    let ico_bytes = encode_ico(&ico_pngs)?;
    let ico_path = resources.join("app-icon.ico");
    fs::write(&ico_path, &ico_bytes)
        .map_err(|err| format!("failed to write {}: {err}", ico_path.display()))?;

    let meta = IconMetadata {
        source: SOURCE_REL,
        origin: PROVENANCE,
        generator: "cargo xtask generate-icon",
        sizes: SIZES,
    };
    let mut meta_json = serde_json::to_string_pretty(&meta)
        .map_err(|err| format!("failed to serialize icon metadata: {err}"))?;
    meta_json.push('\n');
    let meta_path = resources.join("app-icon.ico.json");
    fs::write(&meta_path, meta_json)
        .map_err(|err| format!("failed to write {}: {err}", meta_path.display()))?;

    let size_list: Vec<String> = SIZES.iter().map(u32::to_string).collect();
    println!(
        "Rendered app-icon.png and app-icon.ico: {}",
        size_list.join(", ")
    );
    Ok(())
}

fn render_rgba(tree: &resvg::usvg::Tree, size: u32) -> Result<Vec<u8>> {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)
        .ok_or_else(|| format!("invalid icon dimensions {size}x{size}"))?;
    let svg_size = tree.size();
    let transform = resvg::tiny_skia::Transform::from_scale(
        size as f32 / svg_size.width(),
        size as f32 / svg_size.height(),
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());

    let mut rgba = Vec::with_capacity((size as usize) * (size as usize) * 4);
    for px in pixmap.pixels() {
        let straight = px.demultiply();
        rgba.extend_from_slice(&[
            straight.red(),
            straight.green(),
            straight.blue(),
            straight.alpha(),
        ]);
    }
    Ok(rgba)
}

fn encode_png(
    width: u32,
    height: u32,
    rgba: &[u8],
    text_chunks: Option<&[(&str, &str)]>,
) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        if let Some(chunks) = text_chunks {
            for &(key, value) in chunks {
                encoder
                    .add_text_chunk(key.to_owned(), value.to_owned())
                    .map_err(|err| format!("failed adding PNG text chunk {key}: {err}"))?;
            }
        }
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("failed writing PNG header: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("failed writing PNG image data: {err}"))?;
    }
    Ok(buf)
}

fn encode_ico(entries: &[(u32, Vec<u8>)]) -> Result<Vec<u8>> {
    let count = u16::try_from(entries.len()).map_err(|_| "too many ICO entries".to_owned())?;
    let header_len = 6 + entries.len() * 16;
    let total_payload: usize = entries.iter().map(|(_, png)| png.len()).sum();
    let mut out = Vec::with_capacity(header_len + total_payload);

    // ICONDIR header: reserved=0, type=1 (ICO), count
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_len;
    for (size, png_data) in entries {
        // ICO stores 256 px as 0.
        let dim = u8::try_from(*size).unwrap_or(0);
        let byte_len =
            u32::try_from(png_data.len()).map_err(|_| "ICO entry exceeds u32 size".to_owned())?;
        let offset_u32 =
            u32::try_from(offset).map_err(|_| "ICO offset exceeds u32 size".to_owned())?;
        out.push(dim); // width (0 means 256)
        out.push(dim); // height (0 means 256)
        out.push(0); // color palette count
        out.push(0); // reserved
        out.extend_from_slice(&1u16.to_le_bytes()); // color planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&byte_len.to_le_bytes());
        out.extend_from_slice(&offset_u32.to_le_bytes());
        offset += png_data.len();
    }

    for (_, png_data) in entries {
        out.extend_from_slice(png_data);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_icon_sizes_into_valid_ico() {
        let svg = fs::read(crate::repo_root().join(SOURCE_REL)).expect("read app-icon.svg");
        let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default())
            .expect("parse SVG");
        let mut entries = Vec::new();
        for size in SIZES {
            let rgba = render_rgba(&tree, size).expect("render size");
            let png = encode_png(size, size, &rgba, None).expect("encode PNG");
            assert_eq!(&png[..4], b"\x89PNG");
            entries.push((size, png));
        }
        let ico = encode_ico(&entries).expect("encode ICO");
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0);
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1);
        assert_eq!(
            u16::from_le_bytes([ico[4], ico[5]]),
            u16::try_from(SIZES.len()).unwrap()
        );
    }
}
