#!/usr/bin/env bash
# Build rook's bundles for a release: one tarball per platform holding the host tools, setup.sh and the
# runa-rt, runa-gdb and runa-cc binaries, plus the installer the site serves as /install.sh.
#
#   scripts/bundle.sh [out-dir]
#
# The version is this workspace's. runa-gdb and runa-cc are built from checkouts beside this one (or
# RUNA_GDB_DIR, RUNA_CC_DIR). Linux binaries are static musl builds made with cargo-zigbuild, so zig and
# cargo-zigbuild must be installed (brew install zig; cargo install cargo-zigbuild) together with the
# x86_64-unknown-linux-musl and aarch64-unknown-linux-musl targets.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="${1:-$root/target/bundles}"
gdb_dir="${RUNA_GDB_DIR:-$root/../runa-gdb}"
runa_cc_dir="${RUNA_CC_DIR:-$root/../runa-cc}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "bundle: no version in $root/Cargo.toml" >&2; exit 1; }

# platform name on the site, then the cargo target that builds it
list_platforms=(
  "macos-arm64 aarch64-apple-darwin"
  "linux-x86_64 x86_64-unknown-linux-musl"
  "linux-aarch64 aarch64-unknown-linux-musl"
)

build() {
  # build <checkout> <package> <target>
  local checkout="$1" package="$2" target="$3"
  if [[ "$target" == *-linux-musl ]]; then
    (cd "$checkout" && cargo zigbuild --quiet --release --locked --target "$target" -p "$package")
  else
    (cd "$checkout" && MACOSX_DEPLOYMENT_TARGET=14.2 cargo build --quiet --release --locked --target "$target" -p "$package")
  fi
  echo "$checkout/target/$target/release/$package"
}

rm -rf "$out"
mkdir -p "$out"
for entry in "${list_platforms[@]}"; do
  platform="${entry%% *}"
  target="${entry##* }"
  name="rook-$version"
  stage="$out/stage-$platform/$name"
  mkdir -p "$stage/dist"
  echo "bundle: $name for $platform"
  cp -R "$root/host/bin" "$root/host/skills" "$stage/"
  find "$stage" -name __pycache__ -prune -exec rm -rf {} +
  cp "$root/host/setup.sh" "$stage/setup.sh"
  echo "$version" > "$stage/VERSION"
  cp "$(build "$root" runa-rt "$target")" "$stage/dist/runa-rt"
  cp "$(build "$gdb_dir" runa-gdb "$target")" "$stage/dist/runa-gdb"
  cp "$(build "$runa_cc_dir" runa-cc "$target")" "$stage/dist/runa-cc"
  tar -czf "$out/$name-$platform.tar.gz" -C "$out/stage-$platform" "$name"
  rm -rf "$out/stage-$platform"
done
cp "$root/host/install.sh" "$out/install.sh"
echo "bundle: rook $version in $out"
