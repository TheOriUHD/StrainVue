#!/bin/sh
# Render the README's animations and stills with the app itself, into docs/media/.
# Usage (repository root):  packaging/readme/make-media.sh [part.strainvue]
# The part (default: the bracket load-test example) needs supports and loads.
set -eu
PART=${1:-examples/bracket-loadtest.svs.toml}
WIDTH=${WIDTH:-1440}
TMP=$(mktemp -d)
STRAINVUE_MEDIA="$TMP" STRAINVUE_PART="$PART" \
  cargo test --release -p sv-app --test readme_media -- --ignored --test-threads 1
mkdir -p docs/media
for scene in breaking deformation measuring; do
  ffmpeg -loglevel error -y -framerate 30 -i "$TMP/$scene/%04d.png" -vf \
    "scale=$WIDTH:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=256:stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle" \
    -loop 0 "docs/media/$scene.gif"
done
for still in home setup material; do
  magick "$TMP/stills/$still.png" -resize "${WIDTH}x" -strip "docs/media/$still.png"
done
magick "$TMP/splash/splash.png" -resize "${WIDTH}x" -strip docs/media/splash.png
rm -rf "$TMP"
ls -la docs/media
