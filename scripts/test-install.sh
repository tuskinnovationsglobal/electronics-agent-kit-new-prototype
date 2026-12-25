#!/usr/bin/env bash
# Runs scripts/install.sh against fake packages in a throwaway HOME: which release it picks, that it replaces
# an older source install, that it leaves other people's files alone, and that uninstall removes what it made.
# CI only (on macOS it writes /Applications/EAK.app).
set -euo pipefail
[ "${CI:-}" = true ] || { echo "test-install.sh changes this machine's EAK install; it runs only in CI" >&2; exit 2; }
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
export HOME="$work/home" EAK_NO_LAUNCH=1
unset XDG_DATA_HOME XDG_STATE_HOME
mkdir -p "$HOME/.local/bin" "$work/assets"
bin="$HOME/.local/bin"
die() { echo "test-install: FAILED: $*" >&2; exit 1; }
gone() { for p in "$@"; do [ ! -e "$p" ] || die "$p should be gone"; done; }
says() { [ "$("$bin/$1" --version)" = "$1 9.9.9 (test)" ] || die "$bin/$1 is not the new $1"; }
install_eak() { bash "$repo/scripts/install.sh" "$@"; }

echo "== release selection"
picks() { # picks <tag> [args...]
  local want="$1" out; shift
  out="$(EAK_RELEASES_FILE="$repo/scripts/testdata/releases.json" EAK_RESOLVE_ONLY=1 install_eak "$@")" || die "resolving failed: $out"
  grep -qF "release: $want, asset:" <<<"$out" || die "wanted $want, got: $out"
}
picks v0.2.0-rc.7
picks v0.1.9 --stable
EAK_VERSION=v0.2.0-rc.6 picks v0.2.0-rc.6

fake_programs() { # fake_programs <dir>
  mkdir -p "$1"
  for b in eak eak-mcp eak-desktop; do printf '#!/bin/sh\necho "%s 9.9.9 (test)"\n' "$b" > "$1/$b"; chmod 755 "$1/$b"; done
}
old_command() { printf '#!/bin/sh\n# eak-source-install: managed by the EAK source installer\nexec "%s" "$@"\n' "$2" > "$bin/$1"; chmod 755 "$bin/$1"; }

if [ "$(uname -s)" = Linux ]; then
  asset=eak-linux-x86_64.AppImage
  fake_programs "$work/programs"
  printf '#!/bin/sh\n[ "$1" = --appimage-extract ] || exit 1\nmkdir -p squashfs-root/usr/bin\ncp "%s"/* squashfs-root/usr/bin/\ncp squashfs-root/usr/bin/eak-desktop squashfs-root/AppRun\n' "$work/programs" > "$work/assets/$asset"
  root="$HOME/.local/share/eak"
  mkdir -p "$root/versions/abc"; ln -s versions/abc "$root/current"
  echo commit=abc > "$root/source-install.info"
  old=("$root/versions" "$root/current" "$root/source-install.info")
  sums=(sha256sum)
else
  asset="eak-macos-$(uname -m | sed 's/arm64/aarch64/').dmg"
  app="$work/dmg/EAK.app/Contents"
  fake_programs "$app/MacOS"; echo '<string>dev.eak.desktop</string>' > "$app/Info.plist"
  hdiutil create -quiet -volname EAK -srcfolder "$work/dmg" "$work/assets/$asset"
  mkdir -p "$HOME/Applications/cli" "$HOME/Library/Application Support/EAK-installer"
  cp -R "$work/dmg/EAK.app" "$HOME/Applications/EAK.app"; touch "$HOME/Applications/cli/eak" "$HOME/Applications/cli/eak-mcp"
  echo commit=abc > "$HOME/Library/Application Support/EAK-installer/source-install.info"
  old=("$HOME/Applications/EAK.app" "$HOME/Applications/cli" "$HOME/Library/Application Support/EAK-installer/source-install.info")
  sums=(shasum -a 256)
fi
( cd "$work/assets" && "${sums[@]}" "$asset" > SHA256SUMS )
export EAK_ASSET_DIR="$work/assets"

echo "== replaces an older source install"
old_command eak /nonexistent/eak; old_command eak-mcp /nonexistent/eak-mcp
install_eak
gone "${old[@]}"
says eak; says eak-mcp

echo "== a second run upgrades in place, and somebody else's eak-mcp is left alone"
rm "$bin/eak-mcp"; echo mine > "$bin/eak-mcp"
install_eak
says eak
[ "$(cat "$bin/eak-mcp")" = mine ] || die "a file this installer did not create was overwritten"

echo "== a wrong checksum installs nothing"
cp "$work/assets/SHA256SUMS" "$work/sums"
sed 's/^......../00000000/' "$work/sums" > "$work/assets/SHA256SUMS"
if install_eak; then die "a corrupt download was installed"; fi
cp "$work/sums" "$work/assets/SHA256SUMS"

echo "== uninstall"
install_eak --uninstall
gone "$bin/eak" "$bin/eak-desktop" "$HOME/.local/share/eak/app" /Applications/EAK.app
[ "$(cat "$bin/eak-mcp")" = mine ] || die "uninstall removed a file this installer did not create"
echo "test-install: ok"
