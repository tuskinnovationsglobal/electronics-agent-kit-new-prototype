#!/usr/bin/env bash
# Fails unless every given desktop installer contains eak-desktop, eak and eak-mcp in ONE folder (the app
# looks for eak-mcp beside itself) and the bundled eak and eak-mcp run and report this build's version.
# Usage: bash scripts/check-bundle-contents.sh <file.deb|file.AppImage|file.dmg|file-setup.exe>...
#   EAK_RELEASE_VERSION, EAK_COMMIT: when set, `--version` must name them.
set -euo pipefail
[ $# -gt 0 ] || { echo "usage: check-bundle-contents.sh <installer>..." >&2; exit 2; }
die() { echo "check-bundle-contents: $*" >&2; exit 1; }
work="$(mktemp -d)"
if command -v cygpath >/dev/null 2>&1; then work="$(cygpath -m "$work")"; fi   # Git Bash: 7z needs a Windows path
mnt=""
cleanup() {
  if [ -n "$mnt" ]; then hdiutil detach -quiet "$mnt" || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

check_dir() { # check_dir <installer> <folder> <exe-suffix>
  local b v
  for b in eak-desktop eak eak-mcp; do
    [ -s "$2/$b$3" ] || die "$1 does not contain $b$3 beside the app"
  done
  for b in eak eak-mcp; do
    v="$("$2/$b$3" --version)" || die "$b from $1 does not run"
    case "$v" in "$b ${EAK_RELEASE_VERSION:-}"*) ;; *) die "$b from $1 reports '$v', want version ${EAK_RELEASE_VERSION:-}" ;; esac
    if [ -n "${EAK_COMMIT:-}" ]; then
      case "$v" in *"(${EAK_COMMIT:0:7}"*) ;; *) die "$b from $1 reports '$v', want commit ${EAK_COMMIT:0:7}" ;; esac
    fi
    echo "  $v"
  done
}

n=0
for f in "$@"; do
  [ -s "$f" ] || die "no such installer: $f"
  f="$(cd "$(dirname "$f")" && pwd)/$(basename "$f")"
  n=$((n + 1)); x="$work/$n"; mkdir "$x"
  echo "$(basename "$f"):"
  case "$f" in
    *.deb)
      dpkg-deb -x "$f" "$x"
      check_dir "$f" "$x/usr/bin" "" ;;
    *.AppImage)
      cp "$f" "$x/app"; chmod +x "$x/app"
      ( cd "$x" && ./app --appimage-extract > /dev/null )
      check_dir "$f" "$x/squashfs-root/usr/bin" "" ;;
    *.dmg)
      printf 'Y\n' | hdiutil attach -nobrowse -readonly -quiet -mountpoint "$x" "$f"
      mnt="$x"
      check_dir "$f" "$x/EAK.app/Contents/MacOS" ""
      hdiutil detach -quiet "$x"; mnt="" ;;
    *-setup.exe)
      7z x -y "-o$x" "$f" > /dev/null || die "7z could not unpack $f"
      app="$(find "$x" -name eak-desktop.exe | head -n1)"
      [ -n "$app" ] || die "$f does not contain eak-desktop.exe"
      check_dir "$f" "$(dirname "$app")" .exe ;;
    *) die "unknown installer type: $f" ;;
  esac
done
echo "check-bundle-contents: $n installer(s) carry eak-desktop, eak and eak-mcp"
