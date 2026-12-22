#!/usr/bin/env bash
# Boots a packaged server binary and waits for /health/ready. Needs DATABASE_URL.
set -euo pipefail

binary="$(realpath "${1:?usage: smoke_release.sh <binary>}")"
port="${SMOKE_PORT:-3199}"
workdir="$(mktemp -d)"
log="$workdir/server.log"

chmod +x "$binary"
cd "$workdir"
mkdir -p files logs
env -i PATH=/usr/bin:/bin HOME="$workdir" \
  DATABASE_URL="${DATABASE_URL:?DATABASE_URL is required}" \
  PORT="$port" APP_PORT="$port" BIND_ADDR=127.0.0.1 \
  JWT_SECRET=smoke-test-only-not-a-real-secret-0123456789 \
  FRONTEND_URL=http://localhost:3000 API_URL="http://127.0.0.1:$port" \
  "$binary" >"$log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; rm -rf "$workdir"' EXIT

for _ in $(seq 1 60); do
  if ! kill -0 "$pid" 2>/dev/null; then
    echo "the server exited before becoming ready" >&2
    cat "$log" >&2
    exit 1
  fi
  if curl -fsS --max-time 2 "http://127.0.0.1:$port/health/ready" >/dev/null 2>&1; then
    echo "ready"
    exit 0
  fi
  sleep 1
done

echo "the server did not become ready in 60s" >&2
cat "$log" >&2
exit 1
