#!/usr/bin/env bash
# Puts a concept board of ADR 0075 beside the screen heiko's demo draws
# for it, so the two can be read side by side. Run it from the
# repository's root after `cargo build --release -p heiko`.
#
#   scripts/design-compare.sh <board> <screen> [height] [demo flags…]
#   scripts/design-compare.sh --board <board> [height]
#   scripts/design-compare.sh --gallery [height] [scene]
#   scripts/design-compare.sh --screen <screen> [height] [demo flags…]
#
# <board> names a file in docs/design/0075/ without `.html`; <screen> is
# a `--demo --open` screen. The pictures go to
# $CARGO_TARGET_DIR/design/: <board>.board.png, <board>.app.png and
# <board>.png, the two side by side. A phone board is 390 wide.
#
# `--gallery` shoots the kit's gallery instead (`cargo build --release
# -p heiko-ui-kit --example gallery` first): every piece, drawn with the
# boards' sample content, to gallery.png. With a [scene], named as its
# board is, it shoots that scene alone, to gallery.<scene>.png, at the
# size the board is drawn at.
#
# `--screen` shoots a demo screen alone, for one with no board: to
# screen-<screen>.png, or with `--phone` among the demo flags to
# screen-<screen>.phone.png, cropped to the phone.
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
gallery=""
only_screen=""
if [ "${1:-}" = "--board" ]; then only_board=1; shift; fi
if [ "${1:-}" = "--screen" ]; then only_screen=1; shift; fi
if [ "${1:-}" = "--gallery" ]; then gallery=1; shift; fi

links=$(mktemp -d)
trap 'rm -rf "$links"' EXIT
tools=$(nix build --out-link "$links/tool" --print-out-paths nixpkgs#sway nixpkgs#grim nixpkgs#imagemagick nixpkgs#chromium)
sway=$(echo "$tools" | grep -- '-sway-' | head -1)/bin/sway
grim=$(echo "$tools" | grep -- '-grim-' | head -1)/bin/grim
magick=$(echo "$tools" | grep -- '-imagemagick-' | grep -v -- '-dev' | head -1)/bin/magick
chromium=$(echo "$tools" | grep -- '-chromium-' | head -1)/bin/chromium

host_socket="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/${WAYLAND_DISPLAY:-none}"

# shoot <name> <png> <height> <command…>: runs the command in a headless
# sway of its own, 1440 wide and <height> tall, and grabs the screen.
shoot() {
  local name=$1 png=$2 tall=$3
  shift 3
  # A short path: sway dies when its socket's path passes 108 bytes.
  local run
  run=$(mktemp -d /tmp/heiko-shot.XXXX)
  mkdir -p "$run/xdg" "$run/config" "$run/data"
  printf 'output HEADLESS-1 resolution 1440x%s\ndefault_border none\n' "$tall" > "$run/sway.cfg"
  env -u WAYLAND_DISPLAY -u DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE -u SWAYSOCK \
    XDG_RUNTIME_DIR="$run/xdg" WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
    "$sway" -d -c "$run/sway.cfg" > "$run/sway.log" 2>&1 &
  local sway_pid=$!
  local socket=""
  for _ in $(seq 1 50); do
    socket=$(grep -o "Running compositor on wayland display '[^']*'" "$run/sway.log" |
      sed "s/.*'\(.*\)'/\1/" || true)
    [ -n "$socket" ] && break
    sleep 0.2
  done
  if [ -z "$socket" ] || [ "$run/xdg/$socket" = "$host_socket" ] || [ ! -S "$run/xdg/$socket" ]; then
    echo "$name: no headless sway socket (got '$socket'); refusing" >&2
    kill "$sway_pid" 2>/dev/null || true
    rm -rf "$run"
    exit 1
  fi
  env -u WAYLAND_DISPLAY -u DISPLAY -u HYPRLAND_INSTANCE_SIGNATURE -u SWAYSOCK \
    XDG_RUNTIME_DIR="$run/xdg" WAYLAND_DISPLAY="$socket" \
    XDG_CONFIG_HOME="$run/config" XDG_DATA_HOME="$run/data" \
    "$@" > "$run/app.log" 2>&1 &
  local app_pid=$!
  sleep "${DESIGN_WAIT:-8}"
  XDG_RUNTIME_DIR="$run/xdg" WAYLAND_DISPLAY="$socket" "$grim" "$png"
  kill "$app_pid" "$sway_pid" 2>/dev/null || true
  wait "$app_pid" "$sway_pid" 2>/dev/null || true
  rm -rf "$run"
}

if [ -n "$gallery" ]; then
  height=${1:-900}
  scene=${2:-}
  bin="$target/release/examples/gallery"
  [ -x "$bin" ] || { echo "build the gallery first: cargo build --release -p heiko-ui-kit --example gallery" >&2; exit 1; }
  if [ -n "$scene" ]; then
    png="$out/gallery.$scene.png"
    case $scene in phone-*) height=844 ;; esac
    shoot gallery "$png" "$height" "$bin" --frame "1440x$height" --scene "$scene"
    case $scene in
      phone-*) "$magick" "$png" -crop 390x844+0+0 +repage "$png" ;;
    esac
  else
    png="$out/gallery.png"
    shoot gallery "$png" "$height" "$bin" --frame "1440x$height"
  fi
  echo "$png"
  exit 0
fi

if [ -n "$only_screen" ]; then
  screen=${1:?a demo screen}
  height=${2:-900}
  shift $(( $# < 2 ? $# : 2 ))
  heiko="$target/release/heiko"
  [ -x "$heiko" ] || { echo "build heiko first: cargo build --release -p heiko" >&2; exit 1; }
  png="$out/screen-$screen.png"
  phone=""
  for flag in "$@"; do [ "$flag" = "--phone" ] && phone=1; done
  if [ -n "$phone" ]; then png="$out/screen-$screen.phone.png"; height=844; fi
  shoot "$screen" "$png" "$height" "$heiko" --demo --open "$screen" --frame "1440x$height" "$@"
  # The same crop as a phone board's: the phone in the screen's middle.
  [ -n "$phone" ] && "$magick" "$png" -crop 390x844+525+0 +repage "$png"
  echo "$png"
  exit 0
fi

board=${1:?a board name from docs/design/0075}
[ -f "$root/docs/design/0075/$board.html" ] || { echo "no board docs/design/0075/$board.html" >&2; exit 1; }
if [ -n "$only_board" ]; then screen=""; height=${2:-900}; else
  screen=${2:?a demo screen}; height=${3:-900}; shift $(( $# < 3 ? $# : 3 ))
fi
case $board in phone-*) width=390; height=844 ;; *) width=1440 ;; esac

# The board, at the size the app is shot at.
profile=$(mktemp -d /tmp/heiko-board.XXXX)
"$chromium" --headless=new --disable-gpu --no-first-run --user-data-dir="$profile" \
  --hide-scrollbars --window-size="$width,$height" --virtual-time-budget=8000 \
  --screenshot="$out/$board.board.png" "file://$root/docs/design/0075/$board.html" > /dev/null 2>&1
rm -rf "$profile"
[ -n "$only_board" ] && { echo "$out/$board.board.png"; exit 0; }

heiko="$target/release/heiko"
[ -x "$heiko" ] || { echo "build heiko first: cargo build --release -p heiko" >&2; exit 1; }

phone=()
case $board in phone-*) phone=(--phone) ;; esac
shoot "$board" "$out/$board.app.png" "$height" \
  "$heiko" --demo --open "$screen" --frame "1440x$height" "${phone[@]}" "$@"
# The phone layout draws a 390×844 phone in the middle of the screen,
# which is as tall as the phone.
case $board in
  phone-*) "$magick" "$out/$board.app.png" -crop 390x844+525+0 +repage "$out/$board.app.png" ;;
esac
"$magick" "$out/$board.board.png" "$out/$board.app.png" +append "$out/$board.png"
echo "$out/$board.png"
