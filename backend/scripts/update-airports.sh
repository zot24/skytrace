#!/usr/bin/env bash
# Rebuilds data/airports.tsv from the web app's public/airports.json, which
# `npm run airports` builds from the OurAirports CSV (public domain): its large and medium
# airports. Only what the backend needs is kept: "IDENT<tab>IATA<tab>lat<tab>lon" per line,
# sorted by ident. Names and cities stay in the apps' own copy of the table. Needs node.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
node -e '
const rows = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
const seen = new Set();
const out = [];
for (const [ident, iata, , lat, lon] of rows) {
  if (!/^[A-Z0-9-]{2,8}$/.test(ident) || seen.has(ident)) continue;
  if (!Number.isFinite(lat) || !Number.isFinite(lon)) continue;
  seen.add(ident);
  out.push([ident, /^[A-Z0-9]{3}$/.test(iata) ? iata : "", lat.toFixed(4), lon.toFixed(4)].join("\t"));
}
out.sort();
process.stdout.write(out.join("\n") + "\n");
' "$here/../public/airports.json" > "$here/data/airports.tsv"
wc -l "$here/data/airports.tsv"
