#!/usr/bin/env python3
"""Export Loomterm SVGs from the frozen Loom Visual Identity parameters."""

import argparse
import json
from pathlib import Path
import xml.etree.ElementTree as ET


ICONS = Path(__file__).resolve().parents[1] / "assets" / "icons"
SVG = "http://www.w3.org/2000/svg"
ET.register_namespace("", SVG)


def element(parent, name, **attributes):
    return ET.SubElement(parent, f"{{{SVG}}}{name}", {
        key.replace("_", "-"): format(value, ".12g") if isinstance(value, float) else str(value)
        for key, value in attributes.items()
    })


def render(design, palette, appearance, corner, adapter, macos_frame=False):
    coordinate = design["coordinateSystem"]
    width, height = coordinate["width"], coordinate["height"]
    if macos_frame:
        # Preserve the existing macOS iconset's transparent outer margin.
        width = height = 1024
        side = 824
    else:
        side = width
    svg = ET.Element(f"{{{SVG}}}svg", {
        "width": str(width), "height": str(height), "viewBox": f"0 0 {width} {height}",
    })
    item = design["products"]["loomterm"]
    colors = design["sharedColors"] | item["colors"][palette][appearance]
    radii = design["cornerStyles"][corner]["radii"]
    foreground = svg
    if adapter != "transparent":
        platform = design["platform"]
        shape = platform["shapes"][adapter]
        color = colors[f"platform.background.{appearance}"]
        if adapter == "circle":
            element(svg, "circle", cx=width / 2, cy=height / 2, r=side / 2, fill=color)
        else:
            ratio = shape.get("cornerRadiusRatio")
            radius = side * ratio["numerator"] / ratio["denominator"] if ratio else 0
            element(svg, "rect", x=(width - side) / 2, y=(height - side) / 2,
                    width=side, height=side, rx=radius, fill=color)
        bounds = design["sharedGeometry"]["subjectBounds"]
        scale = side * platform["subjectWidthRatio"] / bounds["width"]
        dx = width / 2 - bounds["centerX"] * scale
        dy = height / 2 - bounds["centerY"] * scale
        foreground = element(svg, "g", transform=f"matrix({scale:.12g} 0 0 {scale:.12g} {dx:.12g} {dy:.12g})")
    for layer in (*design["sharedGeometry"]["pages"], *item["modules"]):
        element(foreground, "rect", x=layer["x"], y=layer["y"],
                width=layer["width"], height=layer["height"],
                rx=radii[layer["radiusRole"]], fill=colors[layer["fillRole"]])
    prompt = item["prompt"]
    element(foreground, "path", d=prompt["path"], fill=prompt["fill"],
            stroke=colors[prompt["strokeRole"]], stroke_width=prompt["strokeWidth"],
            stroke_linecap=prompt["strokeLinecap"], stroke_linejoin=prompt["strokeLinejoin"])
    ET.indent(svg, space="  ")
    return ET.tostring(svg, encoding="utf-8") + b"\n"


def shipped_svgs(design):
    default = design["defaults"]
    for appearance in design["appearances"]:
        for corner in design["cornerStyles"]:
            tone = "" if appearance == "light" else f"-{appearance}"
            radius = "" if corner == default["cornerStyle"] else f"-{corner}"
            yield f"loomterm{tone}{radius}.svg", render(
                design, default["palette"], appearance, corner, default["platformAdapter"]
            )
    yield "loomterm-macos.svg", render(
        design, default["palette"], "light", default["cornerStyle"], "roundedSquare",
        macos_frame=True,
    )


def main():
    design = json.loads((ICONS / "design-parameters.json").read_bytes())
    default = design["defaults"]
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        "With no subcommand, refresh the checked-in SVGs. Regenerate the Windows ICO with "
        "'cargo run --locked --release --example icons -- ico assets/icons/loomterm.svg "
        "assets/icons/loomterm.ico'. scripts/mac-app.sh makes the ICNS at package time."
    ))
    commands = parser.add_subparsers(dest="command")
    commands.add_parser("check", help="check the shipped SVGs against the design parameters")
    variant = commands.add_parser("variant", help="export a single independently configured SVG")
    variant.add_argument("output", type=Path)
    variant.add_argument("--palette", choices=design["palettes"], default=default["palette"])
    variant.add_argument("--appearance", choices=design["appearances"], default=default["previewAppearance"])
    variant.add_argument("--corner", choices=design["cornerStyles"], default=default["cornerStyle"])
    variant.add_argument("--adapter", choices=design["platform"]["shapes"], default=default["platformAdapter"])
    args = parser.parse_args()
    if args.command == "variant":
        args.output.write_bytes(render(design, args.palette, args.appearance, args.corner, args.adapter))
        return
    if args.command == "check":
        stale = [name for name, data in shipped_svgs(design)
                 if not (ICONS / name).is_file() or (ICONS / name).read_bytes().replace(b"\r\n", b"\n") != data]
        if stale:
            parser.exit(1, f"Missing or stale icon SVGs: {', '.join(stale)}\n")
        return
    for name, data in shipped_svgs(design):
        (ICONS / name).write_bytes(data)


if __name__ == "__main__":
    main()
