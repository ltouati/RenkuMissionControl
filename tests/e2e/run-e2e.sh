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
  test -x /boot/system/bin/mc-toggle

  HELP_OUT="$(/boot/system/apps/MissionControl --help)"
  echo "$HELP_OUT" | grep -q "Usage:"
  /boot/system/apps/MissionControl -h >/dev/null

  SC_OUT="$(/boot/system/apps/MissionControl --install-shortcuts)"
  echo "$SC_OUT"
  test -s "$SC_FILE"
  grep -qa "MissionControl" "$SC_FILE"
  grep -qa "mc-toggle" "$SC_FILE"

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

  snap_frame() {
    local zone="$1"
    /boot/system/apps/MissionControl --snap "$zone" >/dev/null
    sleep 0.6
    local frame
    frame="$(hey Terminal get Frame of Window 0 2>/dev/null | grep -oE 'BRect\([^)]+\)' | head -n 1 || true)"
    echo "Frame after --snap ${zone}: ${frame}" >&2
    test -n "$frame"
    printf '%s' "$frame"
  }

  F_LEFT="$(snap_frame left)"
  e2e_screenshot mc_snap_left

  F_RIGHT="$(snap_frame right)"
  test "$F_LEFT" != "$F_RIGHT"
  e2e_screenshot mc_snap_right

  F_TL="$(snap_frame top-left)"
  F_TR="$(snap_frame top-right)"
  F_BL="$(snap_frame bottom-left)"
  F_BR="$(snap_frame bottom-right)"
  e2e_screenshot mc_snap_bottom_right

  F_MAX="$(snap_frame maximize)"
  F_CENTER="$(snap_frame center)"
  e2e_screenshot mc_snap_center

  UNIQUE_FRAMES="$(printf '%s\n' \
    "$F_LEFT" "$F_RIGHT" "$F_TL" "$F_TR" "$F_BL" "$F_BR" "$F_MAX" "$F_CENTER" \
    | sort -u | wc -l | tr -d ' ')"
  echo "Distinct frames across all 8 snap zones: $UNIQUE_FRAMES"
  test "$UNIQUE_FRAMES" -eq 8

  e2e_kill_app "apps/Terminal"
}

case_expose_3x2_mcsw_and_mctg_toggle_ipc() {
  /boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
  /boot/system/apps/StyledEdit < /dev/null > /dev/null 2>&1 &
  sleep 2

  RENKU_MC_TRACE=1 /boot/system/apps/MissionControl --keep-open --force-overlay --grid 3x2 --appearance dark --locale en \
    < /dev/null > /tmp/mc_3x2.log 2>&1 &
  MC_PID=$!
  e2e_wait_proc "apps/MissionControl" 15
  sleep 2.5
  e2e_screenshot mc_expose_3x2_dark
  kill -0 "$MC_PID"

  # Verify enter animation progressed immediately (no frozen multi-frame screenshot hold) and reached Open
  grep -q '\[mc-trace\] f=2 ' /tmp/mc_3x2.log
  ! grep -q '\[mc-trace\] f=2 .*morph=0\.000' /tmp/mc_3x2.log
  grep -q 'phase=Open .*hl=1' /tmp/mc_3x2.log
  ! grep -q 'phase=Entering .*hl=1' /tmp/mc_3x2.log

  # Verify overlay holds active focus so Space/Esc/arrows always reach MissionControl
  hey application/x-vnd.RenkuOS-MissionControl get Active of Window 0 | grep -q TRUE

  # Route 'MCqz' Quick-Zoom peek IPC -> enlarges selected window card, then toggles back to grid
  /boot/system/apps/MissionControl --quick-zoom
  sleep 0.8
  kill -0 "$MC_PID"
  e2e_screenshot mc_quick_zoom
  /boot/system/apps/MissionControl --quick-zoom
  sleep 0.6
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
  ! grep -q 'phase=Exiting .*hl=1' /tmp/mc_3x2.log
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

case_vertical_workspace_switch_2x2() {
  /boot/system/apps/MissionControl --keep-open --force-overlay --grid 2x2 --appearance dark --locale en --workspace 1 \
    < /dev/null > /tmp/mc_2x2_vert.log 2>&1 &
  MC_PID=$!
  e2e_wait_proc "apps/MissionControl" 15
  sleep 2
  kill -0 "$MC_PID"

  # Route vertical 'MCsw' workspace switch IPC (down: Row 1 -> Row 2, up: Row 2 -> Row 1)
  /boot/system/apps/MissionControl --switch-workspace down
  sleep 1
  kill -0 "$MC_PID"
  e2e_screenshot mc_2x2_switch_down

  /boot/system/apps/MissionControl --switch-workspace up
  sleep 1
  kill -0 "$MC_PID"
  e2e_screenshot mc_2x2_switch_up

  # Route 'MCtg' toggle-dismiss IPC -> overlay must self-exit cleanly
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

  # Standalone vertical workspace switches on the OS 2x2 grid
  /boot/system/apps/MissionControl --switch-workspace down --reduce-motion
  sleep 0.5
  /boot/system/apps/MissionControl --switch-workspace up --reduce-motion
  sleep 0.5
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

case_resident_daemon_instant_reopen_and_quit() {
  /boot/system/apps/Terminal < /dev/null > /dev/null 2>&1 &
  sleep 1.5

  # 1. Start hidden resident daemon (0 Hz standby, cached wallpaper)
  RENKU_MC_TRACE=1 /boot/system/apps/MissionControl --daemon --grid 3x1 --appearance dark --locale en \
    < /dev/null > /tmp/mc_daemon.log 2>&1 &
  D_PID=$!
  e2e_wait_proc "apps/MissionControl" 15
  sleep 1.5
  kill -0 "$D_PID"

  # 2. First toggle via fast C++ mc-toggle wakes daemon with active keyboard focus
  /boot/system/bin/mc-toggle
  sleep 1.5
  kill -0 "$D_PID"
  grep -q 'resident-wake ready' /tmp/mc_daemon.log
  hey application/x-vnd.RenkuOS-MissionControl get Hidden of Window 0 | grep -q FALSE
  hey application/x-vnd.RenkuOS-MissionControl get Active of Window 0 | grep -q TRUE
  e2e_screenshot mc_resident_open

  # 3. Second toggle via mc-toggle dismisses Exposé into hidden standby WITHOUT exiting daemon
  /boot/system/bin/mc-toggle
  sleep 1.5
  kill -0 "$D_PID"
  hey application/x-vnd.RenkuOS-MissionControl get Hidden of Window 0 | grep -q TRUE

  # 4. While hidden, --switch-workspace must NOT be swallowed by daemon (passes through cleanly)
  /boot/system/apps/MissionControl --switch-workspace right --reduce-motion
  sleep 0.4
  /boot/system/apps/MissionControl --switch-workspace left --reduce-motion
  sleep 0.4
  kill -0 "$D_PID"

  # 5. Third toggle via mc-toggle re-opens instantaneously with bounded sync captures
  /boot/system/bin/mc-toggle
  sleep 1.2
  kill -0 "$D_PID"
  grep 'resident-wake ready' /tmp/mc_daemon.log || true
  WAKE_COUNT="$(grep -c 'resident-wake ready' /tmp/mc_daemon.log || true)"
  echo "Resident wake count: $WAKE_COUNT"
  test "$WAKE_COUNT" -ge 2
  grep -qE 'resident-wake ready.*sync_cap=[012]([ )]|$)' /tmp/mc_daemon.log

  # 6. mc-toggle --quit forwards flags to MissionControl and shuts down daemon cleanly
  /boot/system/bin/mc-toggle --quit
  EXITED=0
  for _ in $(seq 1 25); do
    if ! kill -0 "$D_PID" 2>/dev/null; then
      EXITED=1
      break
    fi
    sleep 0.25
  done
  test "$EXITED" -eq 1
  wait "$D_PID" 2>/dev/null || true

  e2e_kill_app "apps/Terminal"
}

e2e_run "Symlink, --install-shortcuts (8 bindings) & negative CLI exit-2 checks" case_symlink_shortcuts_and_cli_validation
e2e_run "Deskbar-aware window snapping (all 8 zones: left/right/quarters/maximize/center)" case_keyboard_window_snapping
e2e_run "Live 3x2 Exposé + MCsw workspace switch IPC + MCtg animated toggle-dismiss" case_expose_3x2_mcsw_and_mctg_toggle_ipc
e2e_run "Workspace slide mid-transition (--preview-progress 0.5) & --reduce-motion" case_standalone_workspace_slide_and_reduce_motion
e2e_run "2x2 grid vertical workspace switching (--switch-workspace down/up IPC & standalone)" case_vertical_workspace_switch_2x2
e2e_run "Empty workspace Exposé (Light FR)" case_empty_workspace_light_fr
e2e_run "Resident --daemon 0 Hz standby, cached-wallpaper re-open, hidden MCsw pass-through & --quit" case_resident_daemon_instant_reopen_and_quit
