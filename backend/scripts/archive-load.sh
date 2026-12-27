#!/bin/sh
# Posts one imported day of adsb.lol's archive to a backend: the batch files that
# skytrace-archive wrote, then the manifest, which lists the day in /v1/archive.
#
#   ARCHIVE_IMPORT_KEY=... sh scripts/archive-load.sh archive-out/2026-12-26 https://backend.example
#
# The backend takes them only where its own ARCHIVE_IMPORT_KEY is set to the same value.
# Posting a day twice changes nothing: each leg replaces itself.
set -eu
dir=${1:?usage: archive-load.sh DIR BASE_URL}
base=${2:?usage: archive-load.sh DIR BASE_URL}
: "${ARCHIVE_IMPORT_KEY:?set ARCHIVE_IMPORT_KEY to the import key of the backend}"
if [ ! -f "$dir/manifest.json" ]; then
  echo "$dir has no manifest.json: the importer did not finish this day" >&2
  exit 1
fi
for file in "$dir"/batch-*.json "$dir/manifest.json"; do
  [ -f "$file" ] || continue
  # The key goes to curl on standard input, so no process list shows it.
  printf 'header = "x-archive-key: %s"\n' "$ARCHIVE_IMPORT_KEY" |
    curl --config - -sS --fail-with-body --retry 3 --max-time 300 -H 'content-type: application/json' \
      --data-binary "@$file" "${base%/}/v1/archive/import"
  echo
done
