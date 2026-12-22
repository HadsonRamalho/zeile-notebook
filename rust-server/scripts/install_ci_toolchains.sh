#!/usr/bin/env bash
# Installs on an Ubuntu CI runner the tools the server image ships, so tests that
# compile and run code exercise the same versions as rust-server/Dockerfile.
set -euo pipefail

CLANG_VERSION=14 # Debian bookworm, the base of the server image
GO_VERSION=1.22.0
GO_SHA256=f6c8a87aa03b92c4b0bf3d558e28ea03006eb29db78917daec5cfb6ec1046265
ZIG_VERSION=0.15.2
ZIG_SHA256=02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239
WASMTIME_VERSION=52.0.0
WASMTIME_SHA256=40b9eea23f28010d0de957433dd90bb55e00f985a130b96eb4c4255c8328dab7

downloads="${TOOLCHAIN_DOWNLOADS:-$HOME/.cache/zeile-toolchains}"
mkdir -p "$downloads"

fetch() {
  local url="$1" sha256="$2" file="$downloads/${1##*/}"

  if ! echo "$sha256  $file" | sha256sum --check --status 2>/dev/null; then
    curl --proto '=https' --tlsv1.2 -fsSL --retry 5 --retry-all-errors -o "$file" "$url"
    echo "$sha256  $file" | sha256sum --check --quiet >&2
  fi

  echo "$file"
}

sudo apt-get update -qq
sudo apt-get install -y -qq --no-install-recommends bubblewrap util-linux "clang-$CLANG_VERSION"

go_archive="$(fetch "https://dl.google.com/go/go$GO_VERSION.linux-amd64.tar.gz" "$GO_SHA256")"
sudo rm -rf /usr/local/go
sudo tar -C /usr/local -xzf "$go_archive"

zig_archive="$(fetch "https://ziglang.org/download/$ZIG_VERSION/zig-x86_64-linux-$ZIG_VERSION.tar.xz" "$ZIG_SHA256")"
sudo rm -rf /usr/local/zig
sudo mkdir -p /usr/local/zig
sudo tar -C /usr/local/zig --strip-components=1 -xJf "$zig_archive"

wasmtime_archive="$(fetch "https://github.com/bytecodealliance/wasmtime/releases/download/v$WASMTIME_VERSION/wasmtime-v$WASMTIME_VERSION-x86_64-linux.tar.xz" "$WASMTIME_SHA256")"
sudo tar -C /usr/local/bin --strip-components=1 -xJf "$wasmtime_archive" "wasmtime-v$WASMTIME_VERSION-x86_64-linux/wasmtime"

rustup target add wasm32-wasip1

# Ubuntu 24.04 denies unprivileged user namespaces to unconfined programs. Allow
# them for bwrap alone instead of lifting the restriction for the whole runner.
if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
  sudo tee /etc/apparmor.d/bwrap >/dev/null <<'PROFILE'
abi <abi/4.0>,
include <tunables/global>

profile bwrap /usr/bin/bwrap flags=(unconfined) {
  userns,
}
PROFILE
  sudo apparmor_parser -r /etc/apparmor.d/bwrap
fi

export GO_PATH=/usr/local/go/bin/go
export ZIG_PATH=/usr/local/zig/zig
export CPP_PATH="/usr/bin/clang++-$CLANG_VERSION"
export WASMTIME_PATH=/usr/local/bin/wasmtime

if [ -n "${GITHUB_ENV:-}" ]; then
  for name in GO_PATH ZIG_PATH CPP_PATH WASMTIME_PATH; do
    echo "$name=${!name}" >>"$GITHUB_ENV"
  done
fi

"$GO_PATH" version
"$ZIG_PATH" version
"$CPP_PATH" --version
"$WASMTIME_PATH" --version

# The sandbox must really isolate: own pid namespace, no network, no host /etc.
bwrap --unshare-all --die-with-parent --new-session \
  --ro-bind /usr /usr --ro-bind-try /lib /lib --ro-bind-try /lib64 /lib64 --ro-bind-try /bin /bin \
  --proc /proc --dev /dev --tmpfs /tmp \
  /usr/bin/bash -c '
    set -euo pipefail
    [ ! -e /etc/passwd ]
    [ "$(grep -c : /proc/net/dev)" -eq 1 ]
    [ "$(ls -d /proc/[0-9]* | wc -l)" -lt 10 ]
  '
echo "bwrap isolates processes, network and files on this runner"
