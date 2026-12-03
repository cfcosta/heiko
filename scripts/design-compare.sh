#!/usr/bin/env bash
# Puts a concept board of ADR 0075 beside the screen heiko's demo draws
# for it, so the two can be read side by side. Run it from the
# repository's root after `cargo build --release -p heiko`.
#
#   scripts/design-compare.sh <board> <screen> [height] [demo flags…]
#   scripts/design-compare.sh --board <board> [height]
#
# <board> names a file in docs/design/0075/ without `.html`; <screen> is
# a `--demo --open` screen. The pictures go to
# $CARGO_TARGET_DIR/design/: <board>.board.png, <board>.app.png and
# <board>.png, the two side by side. A phone board is 390 wide.
#
# The board is drawn by a headless browser. The app is drawn in its own
# headless sway and grabbed with grim, so the person's own desktop is
# never drawn or captured: the script unsets the host's Wayland
# variables, gives sway a runtime directory of its own, and refuses to
# go on unless sway's socket is there and is not the host's.
set -euo pipefail

root=$(pwd)
target="${CARGO_TARGET_DIR:-$root/target}"
out="$target/design"
mkdir -p "$out"

only_board=""
if [ "${1:-}" = "--board" ]; then only_board=1; shift; fi
board=${1:?a board name from docs/design/0075}
[ -f "$root/docs/design/0075/$board.html" ] || { echo "no board docs/design/0075/$board.html" >&2; exit 1; }
if [ -n "$only_board" ]; then screen=""; height=${2:-900}; else
  screen=${2:?a demo screen}; height=${3:-900}; shift $(( $# < 3 ? $# : 3 ))
fi
case $board in phone-*) width=390; height=844 ;; *) width=1440 ;; esac

links=$(mktemp -d)
trap 'rm -rf "$links"' EXIT
tools=$(nix build --out-link "$links/tool" --print-out-paths nixpkgs#sway nixpkgs#grim nixpkgs#imagemagick nixpkgs#chromium)
sway=$(echo "$tools" | grep -- '-sway-' | head -1)/bin/sway
grim=$(echo "$tools" | grep -- '-grim-' | head -1)/bin/grim
magick=$(echo "$tools" | grep -- '-imagemagick-' | grep -v -- '-dev' | head -1)/bin/magick
chromium=$(echo "$tools" | grep -- '-chromium-' | head -1)/bin/chromium

# The board, at the size the app is shot at.
profile=$(mktemp -d /tmp/heiko-board.XXXX)
"$chromium" --headless=new --disable-gpu --no-first-run --user-data-dir="$profile" \
  --hide-scrollbars --window-size="$width,$height" --virtual-time-budget=8000 \
  --screenshot="$out/$board.board.png" "file://$root/docs/design/0075/$board.html" > /dev/null 2>&1
rm -rf "$profile"
[ -n "$only_board" ] && { echo "$out/$board.board.png"; exit 0; }

heiko="$target/release/heiko"
[ -x "$heiko" ] || { echo "build heiko first: cargo build --release -p heiko" >&2; exit 1; }

host_socket="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/${WAYLAND_DISPLAY:-none}"
# A short path: sway dies when its socket's path passes 108 bytes.
run=$(mktemp -d /tmp/heiko-shot.XXXX)
mkdir -p "$run/xdg" "$run/config" "$run/data"
printf 'output HEADLESS-1 resolution 1440x%s\ndefault_border none\n' "$height" > "$run/sway.cfg"
env -u WAYLAND_DISPLAY -u DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE -u SWAYSOCK \
  XDG_RUNTIME_DIR="$run/xdg" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
  "$sway" -d -c "$run/sway.cfg" > "$run/sway.log" 2>&1 &
sway_pid=$!
socket=""
for _ in $(seq 1 50); do
  socket=$(grep -o "Running compositor on wayland display '[^']*'" "$run/sway.log" |
    sed "s/.*'\(.*\)'/\1/" || true)
  [ -n "$socket" ] && break
  sleep 0.2
done
if [ -z "$socket" ] || [ "$run/xdg/$socket" = "$host_socket" ] || [ ! -S "$run/xdg/$socket" ]; then
  echo "$board: no headless sway socket (got '$socket'); refusing" >&2
  kill "$sway_pid" 2>/dev/null || true
  rm -rf "$run"
  exit 1
fi
phone=()
case $board in phone-*) phone=(--phone) ;; esac
env -u WAYLAND_DISPLAY -u DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE -u SWAYSOCK \
  XDG_RUNTIME_DIR="$run/xdg" WAYLAND_DISPLAY="$socket" \
  XDG_CONFIG_HOME="$run/config" XDG_DATA_HOME="$run/data" \
  "$heiko" --demo --open "$screen" --frame "1440x$height" "${phone[@]}" "$@" > "$run/heiko.log" 2>&1 &
heiko_pid=$!
sleep "${DESIGN_WAIT:-8}"
XDG_RUNTIME_DIR="$run/xdg" WAYLAND_DISPLAY="$socket" "$grim" "$out/$board.app.png"
kill "$heiko_pid" "$sway_pid" 2>/dev/null || true
wait "$heiko_pid" "$sway_pid" 2>/dev/null || true
rm -rf "$run"
# The phone layout draws a 390×844 phone in the middle of the screen.
case $board in
  phone-*) "$magick" "$out/$board.app.png" -crop 390x844+525+28 +repage "$out/$board.app.png" ;;
esac
"$magick" "$out/$board.board.png" "$out/$board.app.png" +append "$out/$board.png"
echo "$out/$board.png"
