#!/bin/sh
# Reads one UTC day of adsb.lol's archive into batch files, without keeping the download:
# about 3 GB of tar goes straight from GitHub into skytrace-archive. It sends nothing to any
# backend: scripts/archive-load.sh does that.
#
#   sh scripts/archive-day.sh 2026-12-26 [OUT]      OUT is archive-out unless given
#
# Run the days in order with the same OUT, each once: OUT/carry.json holds the flights in the
# air at midnight, and the next day ends them. The importer refuses any day but the next. ARCHIVE_RELEASE names another release of the day,
# such as v2026.12.26-planes-readsb-staging-0 for a day whose prod release is short. ARCHIVE_NO_TRACKS=1
# writes the legs without their tracks: a fifth of the size, and no replay.
set -eu
day=${1:?usage: archive-day.sh YYYY-MM-DD [OUT]}
out=${2:-archive-out}
year=${day%%-*}
release=${ARCHIVE_RELEASE:-v$(echo "$day" | tr - .)-planes-readsb-prod-0}
tracks=
if [ "${ARCHIVE_NO_TRACKS:-0}" = 1 ]; then tracks=--no-tracks; fi
cd "$(dirname "$0")/.."
# The parts of the tar, in order: .tar.aa and .tar.ab, or one .tar for a small day.
parts=$(curl -sSf "https://api.github.com/repos/adsblol/globe_history_$year/releases/tags/$release" |
  grep -o '"browser_download_url": *"[^"]*\.tar[^"]*"' | cut -d '"' -f 4 | sort)
if [ -z "$parts" ]; then
  echo "no release $release in adsblol/globe_history_$year" >&2
  exit 1
fi
cargo build --release --features import --bin skytrace-archive
mkdir -p "$out"
# sh has no pipefail, and a pipe answers with its last command alone. So curl leaves its own
# answer in a file, and a download that failed or came short (curl checks the length each part
# declares) fails the script whatever the importer made of the bytes. The day's manifest is
# then removed, so archive-load.sh refuses the day, and carry.json is put back as it was.
status=$(mktemp)
kept=$(mktemp)
trap 'rm -f "$status" "$kept"' EXIT
had_carry=no
if [ -f "$out/carry.json" ]; then
  cp "$out/carry.json" "$kept"
  had_carry=yes
fi
undo() {
  rm -f "$out/$day/manifest.json"
  if [ "$had_carry" = yes ]; then cp "$kept" "$out/carry.json"; else rm -f "$out/carry.json"; fi
}
echo 1 >"$status"
imported=0
# shellcheck disable=SC2086
{
  downloaded=0
  curl -sSfL $parts || downloaded=$?
  echo "$downloaded" >"$status"
} |
  target/release/skytrace-archive --day "$day" --release "$release" --out "$out" --carry "$out/carry.json" $tracks ||
  imported=$?
downloaded=$(cat "$status")
if [ "$downloaded" != 0 ] || [ "$imported" != 0 ]; then
  undo
  echo "$day was not imported: curl ended with $downloaded and skytrace-archive with $imported" >&2
  exit 1
fi
