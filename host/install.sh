#!/usr/bin/env bash
# rook's installer, served as https://rollrook.com/install.sh:
#   curl -fsSL https://rollrook.com/install.sh | bash
#   curl -fsSL https://rollrook.com/install.sh | bash -s -- --name studio
# It downloads the latest rook bundle for this machine (runa-rt, runa-gdb, runa-cc and rook's host tools),
# checks it against the site's checksum and runs the setup inside it, handing on every option.
set -euo pipefail

ROOK_SITE="${ROOK_SITE:-https://rollrook.com}"

fail() {
  echo -e "\033[0;31m[✗]\033[0m $*" >&2
  exit 1
}

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) platform=macos-arm64 ;;
  Linux-x86_64|Linux-amd64) platform=linux-x86_64 ;;
  Linux-aarch64|Linux-arm64) platform=linux-aarch64 ;;
  *) fail "rook is not built for $(uname -s) $(uname -m); it runs on macOS on Apple silicon and on Linux x86_64 or aarch64" ;;
esac

for tool in curl tar; do
  command -v "$tool" >/dev/null 2>&1 || fail "rook's installer needs $tool"
done
if command -v sha256sum >/dev/null 2>&1; then
  sha256() { sha256sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
  sha256() { shasum -a 256 "$1" | awk '{print $1}'; }
else
  fail "rook's installer needs sha256sum or shasum to check what it downloads"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "Downloading rook for $platform from $ROOK_SITE"
curl -fsSL "$ROOK_SITE/download/toolchain/$platform" -o "$work/rook.tar.gz" \
  || fail "could not download rook from $ROOK_SITE/download/toolchain/$platform"
expected="$(curl -fsSL "$ROOK_SITE/download/toolchain/$platform.sha256" | awk '{print $1}')" \
  || fail "could not read rook's checksum from $ROOK_SITE"
actual="$(sha256 "$work/rook.tar.gz")"
[ -n "$expected" ] && [ "$expected" = "$actual" ] \
  || fail "the downloaded bundle does not match its checksum (expected ${expected:-nothing}, got $actual); run the installer again"

tar -xzf "$work/rook.tar.gz" -C "$work"
bundle="$(find "$work" -mindepth 1 -maxdepth 1 -type d -name 'rook-*' | head -1)"
[ -n "$bundle" ] && [ -f "$bundle/setup.sh" ] || fail "the downloaded bundle holds no setup"

bash "$bundle/setup.sh" "$@"
