#!/bin/sh
# Shipped in the image. Checks that a container started with the current options can
# do its job, so a deploy stops before replacing the running one:
#   docker compose run --rm --no-deps -T api ./preflight.sh
set -eu

fail() {
  echo "preflight: $*" >&2
  exit 1
}

[ "$(id -u)" -ne 0 ] || fail "the server must not run as root"

for dir in files logs; do
  probe=$(mktemp "$dir/.preflight.XXXXXX" 2>/dev/null) ||
    fail "$PWD/$dir is not writable by uid $(id -u); see docs/architecture/container.md"
  rm -f "$probe"
done

# Same namespaces and mounts as the envelope in src/file/mod.rs.
bwrap --unshare-all --die-with-parent --new-session --clearenv \
  --ro-bind /usr /usr --ro-bind-try /lib /lib --ro-bind-try /lib64 /lib64 --ro-bind-try /bin /bin \
  --size 1048576 --tmpfs /tmp --proc /proc --dev /dev --chdir /tmp \
  /usr/bin/prlimit --nproc=64 -- /bin/sh -c '[ ! -e /etc ] && [ ! -e /app ]' ||
  fail "bubblewrap cannot create the code sandbox; see docs/architecture/container.md"

echo "preflight: ok (uid $(id -u))"
