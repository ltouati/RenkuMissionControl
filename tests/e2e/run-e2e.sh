#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Live QEMU E2E suite for RenkuMissionControl:
#   1. Verifies MissionControl installation.
#   2. Opens two real Haiku desktop windows (Terminal + StyledEdit) so Mission
#      Control has live BWindows to enumerate.
#   3. Launches MissionControl overlay (--keep-open --force-overlay --locale fr)
#      and captures a live screenshot of the window exposé.

set -euo pipefail

echo "=== [RenkuMissionControl E2E] Starting ==="
test -x /boot/system/apps/MissionControl

# Open two native windows for MissionControl to enumerate
[ -x /boot/system/apps/Terminal ] && /boot/system/apps/Terminal </dev/null >/dev/null 2>&1 &
[ -x /boot/system/apps/StyledEdit ] && /boot/system/apps/StyledEdit </dev/null >/dev/null 2>&1 &
sleep 2

# Launch MissionControl overview overlay
/boot/system/apps/MissionControl --keep-open --force-overlay --locale fr </dev/null >/tmp/mc_e2e.log 2>&1 &
sleep 3
e2e_wait_proc "/boot/system/apps/MissionControl" 10
e2e_screenshot mission_control_fr
e2e_kill_app "/boot/system/apps/MissionControl"

e2e_kill_app "/boot/system/apps/Terminal"
e2e_kill_app "/boot/system/apps/StyledEdit"
echo "=== [RenkuMissionControl E2E] PASS ==="
