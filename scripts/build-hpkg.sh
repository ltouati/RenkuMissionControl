#!/usr/bin/env bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Package RenkuMissionControl (GPUI app, CLI symlink, HVIF icon, Deskbar menu
# entry, and 5 .catkeys locales) as a standalone RenkuOS x86_64 .hpkg archive.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${VERSION:-0.1.0}"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([~-][A-Za-z0-9.+]+)?$ ]]; then
  echo "Error: invalid VERSION '$VERSION' (expected semver like 0.1.0)" >&2
  exit 1
fi
HAIKU_BUILD="${HAIKU_BUILD:-$ROOT_DIR/../haiku-nvmm/generated.x86_64}"
TOOLS_DIR="$HAIKU_BUILD/objects/linux/x86_64/release/tools"

MC_BIN="${MC_BIN:-$ROOT_DIR/target/x86_64-unknown-haiku/release/renku-mission-control}"
MC_TOGGLE_BIN="${MC_TOGGLE_BIN:-$ROOT_DIR/target/x86_64-unknown-haiku/release/mc-toggle}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist}"

PACKAGE_TOOL="${PACKAGE_TOOL:-}"
if [[ -z "$PACKAGE_TOOL" ]]; then
  if [[ -x "$TOOLS_DIR/package/package" ]]; then
    PACKAGE_TOOL="$TOOLS_DIR/package/package"
  elif command -v package >/dev/null 2>&1; then
    PACKAGE_TOOL="$(command -v package)"
  else
    echo "Error: Haiku 'package' tool not found (set PACKAGE_TOOL or HAIKU_BUILD)." >&2
    exit 1
  fi
fi

RC_TOOL="${RC_TOOL:-$TOOLS_DIR/rc/rc}"
XRES_TOOL="${XRES_TOOL:-$TOOLS_DIR/xres}"
RESATTR_TOOL="${RESATTR_TOOL:-$TOOLS_DIR/resattr/resattr}"
SETTYPE_TOOL="${SETTYPE_TOOL:-$TOOLS_DIR/settype}"

if [[ -d "$HAIKU_BUILD/objects/linux/lib" ]]; then
  export LD_LIBRARY_PATH="$HAIKU_BUILD/objects/linux/lib:${LD_LIBRARY_PATH:-}"
fi

if [[ ! -f "$MC_BIN" ]]; then
  echo "Error: missing binary $MC_BIN. Build first with:" >&2
  echo "  cargo build -Z build-std=std,panic_unwind --release --target x86_64-unknown-haiku" >&2
  exit 1
fi
if command -v readelf >/dev/null 2>&1 && readelf -rW "$MC_BIN" | grep -q "R_X86_64_TPOFF"; then
  echo "Error: $MC_BIN contains R_X86_64_TPOFF relocations unsupported by Haiku runtime_loader" >&2
  exit 1
fi

if [[ ! -f "$MC_TOGGLE_BIN" ]]; then
  CROSS_CXX="${CXX_x86_64_unknown_haiku:-$HAIKU_BUILD/cross-tools-x86_64/bin/x86_64-unknown-haiku-g++}"
  CROSS_SYSROOT="${HAIKU_SYSROOT:-$HAIKU_BUILD/cross-tools-x86_64/sysroot}"
  if [[ -x "$CROSS_CXX" ]]; then
    mkdir -p "$(dirname "$MC_TOGGLE_BIN")"
    "$CROSS_CXX" --sysroot="$CROSS_SYSROOT" -std=c++17 -O2 -s -fno-exceptions -fno-rtti \
      -Wall -Wextra -Werror "$ROOT_DIR/cpp/mc_toggle.cpp" -o "$MC_TOGGLE_BIN" \
      -L"$CROSS_SYSROOT/boot/system/develop/lib" -L"$CROSS_SYSROOT/boot/system/lib" \
      -L/system/develop/lib -L/system/lib -lbe -lroot
  else
    echo "Error: missing fast toggle binary $MC_TOGGLE_BIN and no cross-g++ found." >&2
    exit 1
  fi
fi
if command -v readelf >/dev/null 2>&1 && readelf -rW "$MC_TOGGLE_BIN" | grep -q "R_X86_64_TPOFF"; then
  echo "Error: $MC_TOGGLE_BIN contains R_X86_64_TPOFF relocations unsupported by Haiku runtime_loader" >&2
  exit 1
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

mkdir -p "$STAGE_DIR/apps"
mkdir -p "$STAGE_DIR/bin"
mkdir -p "$STAGE_DIR/data/deskbar/menu/Applications"
mkdir -p "$STAGE_DIR/data/licenses"
mkdir -p "$STAGE_DIR/data/locale/catalogs/application/x-vnd.RenkuOS-MissionControl"
mkdir -p "$OUT_DIR"

cp "$MC_BIN" "$STAGE_DIR/apps/MissionControl"
chmod 0755 "$STAGE_DIR/apps/MissionControl"
cp "$MC_TOGGLE_BIN" "$STAGE_DIR/bin/mc-toggle"
chmod 0755 "$STAGE_DIR/bin/mc-toggle"

# Embed native Haiku HVIF icon, app_signature, app_flags & BFS attributes
if [[ -x "$RC_TOOL" && -x "$XRES_TOOL" ]]; then
  RSRC_TMP="$STAGE_DIR/MissionControl.rsrc"
  "$RC_TOOL" -o "$RSRC_TMP" "$ROOT_DIR/packaging/RenkuMissionControl.rdef"
  "$XRES_TOOL" -o "$STAGE_DIR/apps/MissionControl" "$RSRC_TMP"
  if [[ -x "$RESATTR_TOOL" ]]; then
    "$RESATTR_TOOL" -O -o "$STAGE_DIR/apps/MissionControl" "$RSRC_TMP"
  fi
  if [[ -x "$SETTYPE_TOOL" ]]; then
    "$SETTYPE_TOOL" -t application/x-vnd.Be-elfexecutable "$STAGE_DIR/apps/MissionControl"
  fi
  rm -f "$RSRC_TMP"
else
  python3 "$ROOT_DIR/scripts/embed-rdef.py" --require-bfs-attrs "$STAGE_DIR/apps/MissionControl" "$ROOT_DIR/packaging/RenkuMissionControl.rdef"
fi
python3 "$ROOT_DIR/scripts/embed-rdef.py" --verify "$STAGE_DIR/apps/MissionControl" \
  "application/x-vnd.RenkuOS-MissionControl" "$ROOT_DIR/packaging/RenkuMissionControl.rdef"

ln -sf "../apps/MissionControl" "$STAGE_DIR/bin/renku-mission-control"
ln -sf "../../../../apps/MissionControl" "$STAGE_DIR/data/deskbar/menu/Applications/Mission Control"
cp "$ROOT_DIR/LICENSE" "$STAGE_DIR/data/licenses/MIT"
cp "$ROOT_DIR"/data/locale/catalogs/*.catkeys \
  "$STAGE_DIR/data/locale/catalogs/application/x-vnd.RenkuOS-MissionControl/"

sed "s/@VERSION@/$VERSION/g" "$ROOT_DIR/packaging/PackageInfo.in" > "$STAGE_DIR/.PackageInfo"

HPKG_PATH="$OUT_DIR/renku_mission_control-${VERSION}-1-x86_64.hpkg"
rm -f "$HPKG_PATH"
"$PACKAGE_TOOL" create -C "$STAGE_DIR" "$HPKG_PATH"
PKG_ATTRS="$("$PACKAGE_TOOL" list -a "$HPKG_PATH")"
for req_attr in "<BEOS:ICON" "<BEOS:APP_SIG" "<BEOS:TYPE"; do
  if ! grep -Fq "$req_attr" <<<"$PKG_ATTRS"; then
    echo "Error: $HPKG_PATH is missing required BFS attribute '$req_attr'!" >&2
    exit 1
  fi
done

echo "[OK] Built package: $HPKG_PATH"
"$PACKAGE_TOOL" list "$HPKG_PATH"
