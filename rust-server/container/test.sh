#!/usr/bin/env bash
# Starts the server image with the options of docker-compose.yml and checks what it
# can and cannot do. Usage: test.sh <image>. On a host with AppArmor, run
# install_apparmor.sh first. Everything it creates is removed at the end.
set -euo pipefail

export ZEILE_TEST_IMAGE="${1:?usage: test.sh <image>}"
export COMPOSE_PROJECT_NAME="${COMPOSE_PROJECT_NAME:-zeile-container-test}"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
api="$COMPOSE_PROJECT_NAME-api"
scratch="$COMPOSE_PROJECT_NAME-scratch"

compose() {
  docker compose --env-file "$here/../../env.example" --env-file "$here/../.env.example" \
    -f "$here/../docker-compose.yml" -f "$here/compose.test.yml" "$@"
}

cleanup() {
  status=$?
  [ "$status" -eq 0 ] || compose logs --tail 80 api || true
  compose down --volumes --timeout 5 >/dev/null 2>&1 || true
  docker volume rm "$scratch" >/dev/null 2>&1 || true
  exit "$status"
}
trap cleanup EXIT

fail() {
  echo "FAILED: $*" >&2
  exit 1
}

inspect() {
  docker inspect --format "$1" "$api"
}

echo "== the server starts and runs the four languages"
compose up --detach --quiet-pull --wait db
compose up --detach api
compose exec -T api ./preflight.sh
node "$here/smoke_test.mjs" "http://$(compose port api 3099)"

echo "== privileges of the running server"
server_status="$(compose exec -T api sh -c '
  for exe in /proc/[0-9]*/exe; do
    [ "$(readlink "$exe")" = /app/app ] && cat "${exe%exe}status" && exit
  done')"
grep -E '^(Uid|CapEff|CapBnd|NoNewPrivs|Seccomp):' <<<"$server_status"
grep -qE '^Uid:\s+10001\s+10001\s+10001\s+10001$' <<<"$server_status" || fail "the server is not uid 10001"
for set in CapInh CapPrm CapEff CapBnd CapAmb; do
  grep -qE "^$set:\s+0+$" <<<"$server_status" || fail "$set is not empty"
done
grep -qE '^NoNewPrivs:\s+1$' <<<"$server_status" || fail "no-new-privileges is off"
grep -qE '^Seccomp:\s+2$' <<<"$server_status" || fail "seccomp is off"

apparmor=N
[ "$(cat /sys/module/apparmor/parameters/enabled 2>/dev/null)" != Y ] || apparmor=Y
if [ "$apparmor" = Y ]; then
  [ "$(inspect '{{.AppArmorProfile}}')" = zeile-server ] || fail "wrong AppArmor profile"
fi

echo "== limits"
limits="$(inspect '{{.HostConfig.Memory}} {{.HostConfig.PidsLimit}} {{.HostConfig.NanoCpus}}')"
echo "memory, pids, cpu: $limits"
[ "$limits" = "5368709120 2048 2000000000" ] || fail "unexpected limits"
echo "memory peak: $(compose exec -T api cat /sys/fs/cgroup/memory.peak) bytes"
[ "$(inspect '{{.State.OOMKilled}}')" = false ] || fail "the memory limit is too low"

echo "== files and leftovers"
compose exec -T api sh -c '
  set -e
  [ -n "$(ls logs)" ] && [ -d files/.build-cache ]
  [ -z "$(find files logs ! -user zeile -print -quit)" ]
  ! touch /app/app 2>/dev/null
  ! touch /usr/local/probe 2>/dev/null
' || fail "wrong ownership"
zombies="$(compose exec -T api sh -c 'cat /proc/[0-9]*/status 2>/dev/null | grep -c "^State:.*zombie" || true')"
[ "$zombies" -eq 0 ] || fail "$zombies finished processes were not reaped"

leftovers="$(compose exec -T api sh -c 'cat /proc/[0-9]*/comm 2>/dev/null | grep -c "^bwrap$" || true')"
[ "$leftovers" -eq 0 ] || fail "$leftovers interrupted programs are still running"

# Each option below is granted because the sandbox does not start without it.
with() {
  docker run --rm --cap-drop ALL --security-opt no-new-privileges "$@" "$ZEILE_TEST_IMAGE" ./preflight.sh 2>&1
}
stops() {
  local reason="$1" expected="$2" output
  shift 2
  if output="$(with "$@")"; then fail "should not work: $reason"; fi
  grep -q "$expected" <<<"$output" || fail "$reason: unexpected output: $output"
  echo "stops as expected: $reason"
}

seccomp="seccomp=$here/seccomp.json"
profile="apparmor=zeile-server"
paths="systempaths=unconfined"
sandbox="cannot create the code sandbox"

echo "== nothing is granted without need"
with --security-opt "$seccomp" --security-opt "$profile" --security-opt "$paths"
stops "Docker's seccomp profile" "$sandbox" --security-opt "$profile" --security-opt "$paths"
stops "masked /proc" "$sandbox" --security-opt "$seccomp" --security-opt "$profile"
if [ "$apparmor" = Y ]; then
  stops "Docker's AppArmor profile" "$sandbox" --security-opt "$seccomp" --security-opt "$paths"
  if [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null)" = 1 ]; then
    stops "no AppArmor profile" "$sandbox" --security-opt "$seccomp" --security-opt "$paths" --security-opt apparmor=unconfined
  fi
fi

echo "== the preflight stops a deploy that would not work"
stops "root" "must not run as root" --user 0 --security-opt "$seccomp" --security-opt "$profile" --security-opt "$paths"
docker run --rm --user 0 --volume "$scratch:/app/files" "$ZEILE_TEST_IMAGE" \
  sh -c 'touch files/existing && chown -R root:root files'
stops "files owned by root" "files is not writable" --volume "$scratch:/app/files" \
  --security-opt "$seccomp" --security-opt "$profile" --security-opt "$paths"

echo "container test: ok"
