#!/usr/bin/env python3
"""Rasterize an SVG with librsvg + cairo into a transparent-scaled PNG.

Usage: svg2png.py INPUT.svg OUTPUT.png WIDTH HEIGHT

ImageMagick's built-in SVG renderer drops strokes on rounded rects and
headless Chrome's screenshot timing is flaky at small viewport sizes; librsvg
is present on the Linux dev host and renders the PWA geometry exactly.
"""

import sys

import cairo
import gi

gi.require_version("Rsvg", "2.0")
from gi.repository import Rsvg  # noqa: E402


def main() -> None:
    svg_path, png_path, width, height = (
        sys.argv[1],
        sys.argv[2],
        int(sys.argv[3]),
        int(sys.argv[4]),
    )
    handle = Rsvg.Handle.new_from_file(svg_path)
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, width, height)
    context = cairo.Context(surface)
    viewport = Rsvg.Rectangle()
    viewport.x = 0
    viewport.y = 0
    viewport.width = width
    viewport.height = height
    handle.render_document(context, viewport)
    surface.write_to_png(png_path)


if __name__ == "__main__":
    main()
