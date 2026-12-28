#!/bin/sh
# Each page of site/ asks for its style sheet and its script by a name that
# ends in a marker, ?v= and the first twelve characters of the file's
# SHA-256. Cloudflare and a visitor's browser keep a script or style sheet
# for hours, and on 27 December 2026 they went on giving an old home.js to a
# new page. With the marker a changed file has a new name, and a kept copy
# of the old one is never asked for.
#
#   sh deploy/site_markers.sh           writes the markers into the pages
#   sh deploy/site_markers.sh --check   fails if a marker is missing or stale
#
# The Site workflow runs the check, so a page with a stale marker is not
# published. The file is measured without carriage returns, so the marker is
# the same on Windows as on the machine that publishes.
set -eu
cd "$(dirname "$0")/../site"
check=0
[ "${1:-}" = "--check" ] && check=1
bad=0
for page in $(find . -name '*.html'); do
  dir=$(dirname "$page")
  for link in $(grep -oE '(src|href)="[^":]*\.(js|css)(\?v=[0-9a-f]*)?"' "$page" | cut -d'"' -f2); do
    file=${link%%\?*}
    [ -f "$dir/$file" ] || { echo "$page: $file is not a file of the site"; bad=1; continue; }
    want="$file?v=$(tr -d '\r' < "$dir/$file" | sha256sum | cut -c1-12)"
    [ "$link" = "$want" ] && continue
    if [ "$check" = 1 ]; then
      echo "$page: asks for $link, and the file as it is now is $want"; bad=1
    else
      # In sed's plain patterns a full stop stands for any character and a
      # question mark for itself.
      old=$(printf '%s' "$link" | sed 's/[.]/\\&/g')
      sed -i "s|\"$old\"|\"$want\"|" "$page"
      grep -q "\"$want\"" "$page" || { echo "$page: $link could not be rewritten"; bad=1; continue; }
      echo "$page: $link -> $want"
    fi
  done
done
[ "$bad" = 0 ] || { echo "Run: sh deploy/site_markers.sh"; exit 1; }
