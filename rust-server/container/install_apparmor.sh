#!/usr/bin/env bash
# Installs the AppArmor profile that docker-compose.yml asks for. Run it with sudo on
# the Docker host, once and again whenever apparmor-profile changes. The host loads it
# again on every boot. Uninstall: apparmor_parser -R <file>, then delete the file.
set -euo pipefail

source_file="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/apparmor-profile"
target="${APPARMOR_DIR:-/etc/apparmor.d}/zeile-server"

if [ "$(cat /sys/module/apparmor/parameters/enabled 2>/dev/null)" != Y ]; then
  echo "AppArmor is not enabled on this host: nothing to install."
  exit 0
fi

if [ -e /etc/apparmor.d/abi/4.0 ]; then
  install -m 644 "$source_file" "$target"
else
  # Before AppArmor 4 user namespaces are not mediated and the rule does not parse.
  sed -e '/^abi <abi\/4.0>,$/d' -e '/^  userns,$/d' "$source_file" >"$target"
  chmod 644 "$target"
fi

apparmor_parser -r "$target"
echo "AppArmor profile zeile-server loaded from $target"
