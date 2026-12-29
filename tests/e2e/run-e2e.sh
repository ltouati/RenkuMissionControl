#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Deep QEMU E2E test suite for RenkuMissionControl with per-case ✓/✗ reporting.

set -euo pipefail

SC_FILE="/boot/home/config/settings/shortcuts_settings"

case_symlink_shortcuts_and_cli_validation() {
  test -x /boot/system/apps/MissionControl
  test -x /boot/system/bin/renku-mission-control

  SC_OUT="$(/boot/system/apps/MissionControl --install-shortcuts)"
  echo "$SC_OUT"
  test -s "$SC_FILE"
  grep -qa "MissionControl" "$SC_FILE"

  # Negative CLI validation must exit 2
  RC1=0
  /boot/system/apps/MissionControl --snap invalid_zone >/dev/null 2>&1 || RC1=$?
  test "$RC1" -eq 2
  RC2=0
  /boot/system/apps/MissionControl --switch-workspace diagonal >/dev/null 2>&1 || RC2=$?
  test "$RC2" -eq 2
}

case_keyboard_window_snapping() {
  /boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
  sleep 2

  /boot/system/apps/MissionControl --snap left
  sleep 0.8
  F_LEFT="$(hey Terminal get Frame of Window 0 2>/dev/null | grep -i BRect || true)"
  echo "Frame after --snap left: $F_LEFT"
  e2e_screenshot mc_snap_left

  /boot/system/apps/MissionControl --snap right
  sleep 0.8
  F_RIGHT="$(hey Terminal get Frame of Window 0 2>/dev/null | grep -i BRect || true)"
  echo "Frame after --snap right: $F_RIGHT"
  test -n "$F_LEFT" && test -n "$F_RIGHT" && test "$F_LEFT" != "$F_RIGHT"
  e2e_screenshot mc_snap_right

  /boot/system/apps/MissionControl --snap maximize
  sleep 0.5
  /boot/system/apps/MissionControl --snap center
  sleep 0.5
  e2e_kill_app "apps/Terminal"
}

case_expose_3x2_mcsw_and_mctg_toggle_ipc() {
  /boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
  /boot/system/apps/StyledEdit < /dev/null > /dev/null 2>&1 &
  sleep 2

  /boot/system/apps/MissionControl --keep-open --force-overlay --grid 3x2 --appearance dark --locale en \
    < /dev/null > /tmp/mc_3x2.log 2>&1 &
  MC_PID=$!
  e2e_wait_proc "apps/MissionControl" 15
  sleep 2.5
  e2e_screenshot mc_expose_3x2_dark
  kill -0 "$MC_PID"

  # Route 'MCsw' workspace switch IPC into live overlay
  /boot/system/apps/MissionControl --switch-workspace right
  sleep 1
  kill -0 "$MC_PID"
  e2e_screenshot mc_expose_switched

  # Route 'MCtg' animated toggle-dismiss IPC -> overlay must self-exit cleanly!
  /boot/system/apps/MissionControl
  DISMISSED=0
  for _ in $(seq 1 25); do
    if ! kill -0 "$MC_PID" 2>/dev/null; then
      DISMISSED=1
      break
    fi
    sleep 0.25
  done
  test "$DISMISSED" -eq 1
  wait "$MC_PID" 2>/dev/null || true

  e2e_kill_app "apps/Terminal"
  e2e_kill_app "apps/StyledEdit"
}

case_standalone_workspace_slide_and_reduce_motion() {
  /boot/system/apps/MissionControl --switch-workspace right --force-overlay --keep-open --preview-progress 0.5 --locale en \
    < /dev/null > /tmp/mc_slide.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/MissionControl" 15
  sleep 2
  e2e_screenshot mc_slide_mid
  kill -0 "$PID"
  e2e_kill_app "apps/MissionControl"
  wait "$PID" 2>/dev/null || true

  /boot/system/apps/MissionControl --switch-workspace right --reduce-motion
  sleep 0.5
  /boot/system/apps/MissionControl --switch-workspace left --reduce-motion
}

case_empty_workspace_light_fr() {
  /boot/system/apps/MissionControl --keep-open --force-overlay --appearance light --locale fr --workspace 1 \
    < /dev/null > /tmp/mc_empty_fr.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/MissionControl" 15
  sleep 2
  e2e_screenshot mc_empty_light_fr
  kill -0 "$PID"
  /boot/system/apps/MissionControl >/dev/null 2>&1 || e2e_kill_app "apps/MissionControl"
  wait "$PID" 2>/dev/null || true
}

e2e_run "Symlink, --install-shortcuts (8 bindings) & negative CLI exit-2 checks" case_symlink_shortcuts_and_cli_validation
e2e_run "Deskbar-aware window snapping (--snap left/right/maximize/center)" case_keyboard_window_snapping
e2e_run "Live 3x2 Exposé + MCsw workspace switch IPC + MCtg animated toggle-dismiss" case_expose_3x2_mcsw_and_mctg_toggle_ipc
e2e_run "Workspace slide mid-transition (--preview-progress 0.5) & --reduce-motion" case_standalone_workspace_slide_and_reduce_motion
e2e_run "Empty workspace Exposé (Light FR)" case_empty_workspace_light_fr
