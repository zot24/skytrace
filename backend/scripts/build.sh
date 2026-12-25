#!/bin/sh
# The build a deployment runs, from wrangler.toml: the web app, then the Worker with the web
# app's files embedded (build.rs), so one origin serves the site and the API.
#
#   SKYTRACE_WEB=0 sh scripts/build.sh    the API alone, without Node
#
# Arguments go to worker-build after --release.
set -eu
cd "$(dirname "$0")/.."
if [ "${SKYTRACE_WEB:-1}" != 0 ]; then
  [ -d ../node_modules ] || { echo "build.sh: run 'npm ci' at the repository root first, or set SKYTRACE_WEB=0" >&2; exit 1; }
  # The site reads the Worker that serves it, whatever host that is.
  (cd .. && VITE_SKYTRACE_API="${VITE_SKYTRACE_API:-self}" npm run build)
  SKYTRACE_WEB_DIR="$(cd ../dist && pwd)"
  export SKYTRACE_WEB_DIR
else
  unset SKYTRACE_WEB_DIR
fi
exec worker-build --release "$@"
