#!/usr/bin/env bash
# Rebuilds data/airlines.tsv from the airlines table of VRS standing data (CC0,
# github.com/vradarserver/standing-data). Only airlines with both a 3-letter ICAO code and a
# 2-character IATA code are kept. Format: "IATA<tab>ICAO<tab>Name" per line, sorted, after a
# first line "#vrs <commit> <iso date>". Needs git and python3.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
git clone -q --depth 1 https://github.com/vradarserver/standing-data "$tmp/vrs"
sha="$(git -C "$tmp/vrs" log -1 --format=%H)"
date="$(git -C "$tmp/vrs" log -1 --format=%cI)"
{
  echo "#vrs $sha $date"
  python3 -I - "$tmp/vrs/airlines/schema-01/airlines.csv" <<'EOF'
import csv, html, re, sys
rows = set()
with open(sys.argv[1], encoding="utf-8-sig", newline="") as f:
    for r in csv.DictReader(f):
        icao, iata = r["ICAO"].strip().upper(), r["IATA"].strip().upper()
        if re.fullmatch(r"[A-Z]{3}", icao) and re.fullmatch(r"[A-Z0-9]{2}", iata):
            name = " ".join(html.unescape(r["Name"]).split())
            rows.add((iata, icao, name))
for row in sorted(rows):
    print("\t".join(row))
EOF
} > "$here/data/airlines.tsv"
wc -l "$here/data/airlines.tsv"
