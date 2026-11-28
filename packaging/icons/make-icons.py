#!/usr/bin/env python3
"""Draw the StrainVue app icon ("Sv" in the stress colour bands on a dark tile) and
export every size the platforms need.

Run from this folder:  python3 make-icons.py
Needs Google Chrome (renders the SVG exactly), ImageMagick (resizing, .ico) and iconutil
(.icns, macOS).
Outputs (committed, so builds need neither tool):
  icon.svg            master artwork, macOS layout (tile with margin, soft shadow)
  icon-full.svg       full-bleed tile (Windows, window icon)
  StrainVue.icns      macOS app icon
  strainvue.ico       Windows exe/installer icon (16-256 px)
  icon-256.png        window icon embedded in the app
"""
import os, shutil, subprocess, tempfile

TURBO = ["#30123B", "#4145AB", "#4675ED", "#39A2FC", "#1BCFD4", "#24ECA6", "#61FC6C", "#A4FC3B",
         "#D1E834", "#F3C63A", "#FE9B2D", "#F36315", "#D93806", "#B11901", "#7A0403"]


def svg(margin, shadow):
    """'Sv' banded in the stress colour scale on a dark tile. `margin` is the space around
    the tile on the 1024 canvas (macOS icons leave ~100 px; Windows fills the square)."""
    k = (1024 - 2 * margin) / 824          # scale relative to the macOS layout
    o = margin
    s = 1024 - 2 * margin
    r = 185 * k
    tx = lambda v: o + (v - 100) * k        # macOS-layout coordinate to this canvas
    cols = TURBO[1:14]
    n = len(cols)
    stops = "".join(f'<stop offset="{i / n}" stop-color="{c}"/><stop offset="{(i + 1) / n}" stop-color="{c}"/>'
                    for i, c in enumerate(cols))
    shadow_def = ('<filter id="sh" x="-20%" y="-20%" width="140%" height="140%"><feDropShadow dx="0" dy="14" '
                  'stdDeviation="18" flood-color="#000" flood-opacity="0.35"/></filter>') if shadow else ""
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#232A36"/><stop offset="1" stop-color="#0D1016"/>
    </linearGradient>
    <linearGradient id="g" gradientUnits="userSpaceOnUse" x1="{tx(250)}" y1="{tx(260)}" x2="{tx(780)}" y2="{tx(740)}">{stops}</linearGradient>
    {shadow_def}
  </defs>
  <g{' filter="url(#sh)"' if shadow else ''}><rect x="{o}" y="{o}" width="{s}" height="{s}" rx="{r}" fill="url(#bg)"/></g>
  <rect x="{o + 3}" y="{o + 3}" width="{s - 6}" height="{s - 6}" rx="{r - 3}" fill="none" stroke="#fff" stroke-opacity="0.10" stroke-width="5"/>
  <text x="{tx(512)}" y="{tx(712)}" text-anchor="middle" font-family="Helvetica Neue, Arial" font-weight="800"
        font-size="{560 * k}" letter-spacing="{-14 * k}" fill="url(#g)">Sv</text>
</svg>
"""


here = os.path.dirname(os.path.abspath(__file__))
open(os.path.join(here, "icon.svg"), "w").write(svg(100, True))
open(os.path.join(here, "icon-full.svg"), "w").write(svg(24, False))

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"

def render(src, out):
    """SVG to a 1024 px PNG with a transparent background, by headless Chrome."""
    html = os.path.join(tempfile.mkdtemp(), "icon.html")
    open(html, "w").write(
        '<html><body style="margin:0;background:transparent">' + open(src).read() + "</body></html>"
    )
    subprocess.run(
        [CHROME, "--headless", "--disable-gpu", "--hide-scrollbars", "--default-background-color=00000000",
         "--window-size=1024,1024", f"--screenshot={out}", "file://" + html],
        check=True, capture_output=True,
    )

masters = {}
for name in ["icon.svg", "icon-full.svg"]:
    masters[name] = os.path.join(tempfile.mkdtemp(), name + ".png")
    render(os.path.join(here, name), masters[name])

def png(src, size, out):
    subprocess.run(["magick", masters[os.path.basename(src)], "-filter", "Lanczos", "-resize", f"{size}x{size}", out], check=True)

tmp = tempfile.mkdtemp()
# macOS .icns
iconset = os.path.join(tmp, "StrainVue.iconset")
os.makedirs(iconset)
for size in [16, 32, 128, 256, 512]:
    png(os.path.join(here, "icon.svg"), size, os.path.join(iconset, f"icon_{size}x{size}.png"))
    png(os.path.join(here, "icon.svg"), size * 2, os.path.join(iconset, f"icon_{size}x{size}@2x.png"))
subprocess.run(["iconutil", "-c", "icns", iconset, "-o", os.path.join(here, "StrainVue.icns")], check=True)
# Windows .ico and the window icon
sizes = [16, 24, 32, 48, 64, 128, 256]
pngs = []
for size in sizes:
    p = os.path.join(tmp, f"w{size}.png")
    png(os.path.join(here, "icon-full.svg"), size, p)
    pngs.append(p)
subprocess.run(["magick", *pngs, os.path.join(here, "strainvue.ico")], check=True)
shutil.copy(os.path.join(tmp, "w256.png"), os.path.join(here, "icon-256.png"))
png(os.path.join(here, "icon.svg"), 1024, os.path.join(here, "icon-1024.png"))
print("icons written to", here)
