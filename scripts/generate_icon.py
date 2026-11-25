"""Render the original app-icon.svg to PNG and Windows multi-resolution ICO.

Developer-only dependencies: Pillow and resvg-py. The app/build does not need them.
"""
import io
import json
from pathlib import Path

import resvg_py
from PIL import Image
from PIL.PngImagePlugin import PngInfo

ROOT = Path(__file__).resolve().parents[1]
RESOURCES = ROOT / "resources"
SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
SOURCE = RESOURCES / "app-icon.svg"
PROVENANCE = "Original ZZZ-Fetcher geometric Z monogram inside a Service Line Blue drive-disc ring with a live amber node on a matte black plate and graphite rail housing, authored as resources/app-icon.svg. No external artwork or font glyphs."


def main():
    images = [
        Image.open(io.BytesIO(resvg_py.svg_to_bytes(svg_path=str(SOURCE), width=size, height=size, skip_system_fonts=True))).convert("RGBA")
        for size in SIZES
    ]
    metadata = PngInfo()
    metadata.add_text("Source", "resources/app-icon.svg")
    metadata.add_text("Description", PROVENANCE)
    images[-1].save(RESOURCES / "app-icon.png", pnginfo=metadata)
    images[-1].save(
        RESOURCES / "app-icon.ico", format="ICO",
        sizes=[(size, size) for size in SIZES], append_images=images[:-1],
    )
    _ = (RESOURCES / "app-icon.ico.json").write_text(
        json.dumps({"source": "resources/app-icon.svg", "origin": PROVENANCE,
                    "generator": "scripts/generate_icon.py", "sizes": SIZES}, indent=2) + "\n",
        encoding="utf-8",
    )
    print("Rendered app-icon.png and app-icon.ico: " + ", ".join(map(str, SIZES)))


if __name__ == "__main__":
    main()
