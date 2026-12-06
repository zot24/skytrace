#!/usr/bin/env bash
# Runs the backend under wrangler dev against the real feeds and prints what a few ticks
# produced. Each tick spends real feed budget: 44 adsb.fi calls, 6 FlyItalyADSB calls when
# FLYITALY_API_KEY is in .dev.vars, and OpenSky and adsb.lol when they are due.
# Usage: backend/scripts/live-check.sh [ticks]
# With VIEW_BBOX=minLon,minLat,maxLon,maxLat it also requests /v1/aircraft for that box
# every 10 s while the ticks run, and prints whether adsb.fi aimed at it.
set -uo pipefail
cd "$(dirname "$0")/.."
command -v worker-build >/dev/null || { echo "worker-build is not on PATH. See backend/README.md." >&2; exit 1; }
TICKS=${1:-4}
PORT=${PORT:-8789}
WRANGLER=${WRANGLER:-npx wrangler@4.169.0}
VIEW_BBOX=${VIEW_BBOX:-}
LOG=$(mktemp)
TICK_LOG=$(mktemp)
VIEWER=
$WRANGLER dev --test-scheduled --port "$PORT" --var OPENSKY_EVERY_S:120 >"$LOG" 2>&1 &
PID=$!
trap 'kill $PID $VIEWER 2>/dev/null; wait $PID 2>/dev/null; rm -f "$LOG" "$TICK_LOG"' EXIT
URL=http://127.0.0.1:$PORT
for _ in $(seq 150); do curl -sf "$URL/health" >/dev/null && break; sleep 2; done
curl -sf "$URL/health" >/dev/null || { cat "$LOG"; exit 1; }

if [ -n "$VIEW_BBOX" ]; then
	(while true; do curl -s "$URL/v1/aircraft?bbox=$VIEW_BBOX" >/dev/null; sleep 10; done) &
	VIEWER=$!
fi

echo "before any tick: $(grep -o '{"restored_open_stays[^}]*}' "$LOG" | tail -1)"
for i in $(seq "$TICKS"); do
	start=$(date +%s)
	curl -s "$URL/__scheduled?cron=*+*+*+*+*" >/dev/null
	curl -s "$URL/health" | python3 -I -c "
import json, sys
t = json.load(sys.stdin)['last_tick']
with open(sys.argv[1], 'a') as f:
    f.write(json.dumps(t) + '\n')
calls = {k: v['calls'] for k, v in t['polls'].items()}
errors = sum(len(v['errors']) for v in t['polls'].values())
centres = {tuple(c) for c in t['polls'].get('adsb.fi', {}).get('centres', [])}
print(f'tick $i', calls, 'errors', errors, 'live', t['live'], 'stationary', t['stationary'], 'took_ms', t['took_ms'],
      'adsb.fi centres', len(centres))" "$TICK_LOG"
	left=$((60 - ($(date +%s) - start)))
	[ "$i" -lt "$TICKS" ] && [ "$left" -gt 0 ] && sleep "$left"
done

curl -s "$URL/v1/sources" | python3 -I -c "
import json, sys
for s in json.load(sys.stdin)['sources']:
    h = s['hour']
    print(f\"{s['src']:9} polls={h['polls']} errors={h['errors']} compared={h['compared']} outliers={h['outliers']} dev_p50_m={h['dev_p50_m']} age_p50_s={h['age_p50_s']}\")"
curl -s "$URL/v1/aircraft" | python3 -I -c "
import collections, json, sys
d = json.load(sys.stdin)
rows, now = d['aircraft'], d['now_ms']
by_src = collections.Counter(r['src'] for r in rows).most_common()
print('live', d['count'], 'by src', {s: f'{n} ({100 * n / len(rows):.1f}%)' for s, n in by_src})
print('fix age in minutes', dict(sorted(collections.Counter(min((now - r['fix_ms']) // 60000, 3) for r in rows).items())))
def q(values, p):
    values = sorted(values)
    return values[min(len(values) - 1, int(p * len(values)))]
if rows:
    ages = [(now - r['fix_ms']) / 1000 for r in rows]
    errs = [r['err_m'] for r in rows]
    print(f'fix age p50 {q(ages, 0.5):.1f} s, p90 {q(ages, 0.9):.1f} s. err_m p50 {q(errs, 0.5):.0f}, p90 {q(errs, 0.9):.0f}')"
python3 -I - "$URL" <<'EOF'
import json, math, sys, urllib.request
stays = json.load(urllib.request.urlopen(sys.argv[1] + "/v1/stationary"))["stays"]
airports = [(a[3], a[4]) for a in json.load(open("../public/airports.json"))]
def km(lat1, lon1, lat2, lon2):
    x = math.radians(lon2 - lon1) * math.cos(math.radians((lat1 + lat2) / 2))
    return 6371 * math.hypot(x, math.radians(lat2 - lat1))
near = sum(1 for s in stays if any(km(s["lat"], s["lon"], lat, lon) <= 3 for lat, lon in airports))
print(f"open stays {len(stays)}, within 3 km of an airport in public/airports.json: {near}")
EOF
if [ -n "$VIEW_BBOX" ]; then
	python3 -I - "$VIEW_BBOX" "$TICK_LOG" <<'EOF'
import json, math, sys
min_lon, min_lat, max_lon, max_lat = map(float, sys.argv[1].split(","))
lat = (min_lat + max_lat) / 2
lon = (min_lon + max_lon) / 2 if min_lon <= max_lon else ((min_lon + max_lon + 360) / 2 + 180) % 360 - 180
def km(a, b):
    h = math.sin(math.radians(b[0] - a[0]) / 2) ** 2 + math.cos(math.radians(a[0])) * math.cos(
        math.radians(b[0])) * math.sin(math.radians(b[1] - a[1]) / 2) ** 2
    return 2 * 6371.0088 * math.asin(math.sqrt(h))
for i, line in enumerate(open(sys.argv[2]), 1):
    centres = json.loads(line)["polls"].get("adsb.fi", {}).get("centres", [])
    near = sum(1 for c in centres if km((lat, lon), c) <= 463)
    print(f"tick {i}: {'yes' if near else 'no'}, {near} of {len(centres)} adsb.fi centres within 463 km of ({lat:.1f}, {lon:.1f})")
EOF
fi
