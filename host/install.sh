#!/usr/bin/env bash
# rook's installer, served as https://rollrook.com/install.sh:
#   curl -fsSL https://rollrook.com/install.sh | bash
#   curl -fsSL https://rollrook.com/install.sh | bash -s -- --name studio
#   curl -fsSL https://rollrook.com/install.sh | bash -s -- --version 0.7.6
# It downloads the latest rook bundle for this machine (runa-rt, runa-gdb, runa-cc and rook's host tools),
# or exactly the release --version names, checks it against the site's checksum and runs the setup inside
# it, handing on every other option.
set -euo pipefail

ROOK_SITE="${ROOK_SITE:-https://rollrook.com}"
ROOK_VERSION_PATTERN='^v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$'

fail() {
  echo -e "\033[0;31m[✗]\033[0m $*" >&2
  exit 1
}

version=""
setup_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || fail "--version needs a release, such as 0.7.6"; version="$2"; shift 2 ;;
    --version=*) version="${1#--version=}"; shift ;;
    *) setup_args+=("$1"); shift ;;
  esac
done
if [ -n "$version" ]; then
  [[ "$version" =~ $ROOK_VERSION_PATTERN ]] || fail "$version is not a rook version, such as 0.7.6"
  version="${version#v}"
fi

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

if [ -n "$version" ]; then
  download="$ROOK_SITE/download/toolchain/$version/$platform"
  echo "Downloading rook $version for $platform from $ROOK_SITE"
else
  download="$ROOK_SITE/download/toolchain/$platform"
  echo "Downloading rook for $platform from $ROOK_SITE"
fi
curl -fsSL "$download" -o "$work/rook.tar.gz" \
  || fail "could not download rook${version:+ $version} from $download"
expected="$(curl -fsSL "$download.sha256" | awk '{print $1}')" \
  || fail "could not read rook's checksum from $download.sha256"
actual="$(sha256 "$work/rook.tar.gz")"
[ -n "$expected" ] && [ "$expected" = "$actual" ] \
  || fail "the downloaded bundle does not match its checksum (expected ${expected:-nothing}, got $actual); run the installer again"

tar -xzf "$work/rook.tar.gz" -C "$work"
bundle="$(find "$work" -mindepth 1 -maxdepth 1 -type d -name 'rook-*' | head -1)"
[ -n "$bundle" ] && [ -f "$bundle/setup.sh" ] || fail "the downloaded bundle holds no setup"

if [ -n "$version" ] && [ -f "$bundle/VERSION" ] && [ "$(tr -d '[:space:]' < "$bundle/VERSION")" != "$version" ]; then
  fail "the downloaded bundle is rook $(tr -d '[:space:]' < "$bundle/VERSION"), not $version"
fi

bash "$bundle/setup.sh" ${setup_args[@]+"${setup_args[@]}"}
