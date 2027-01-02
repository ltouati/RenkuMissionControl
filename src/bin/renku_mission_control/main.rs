// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! RenkuOS Mission Control — fullscreen GPUI live window overview (Exposé),
//! interactive 16:9 workspace strip with drag-and-drop, smooth `keyframe` +
//! GPUI `SpringAnimation` 60/120Hz animations, and keyboard window snapping.

#![forbid(unsafe_code)]

mod render;
mod types;
mod view;

use crate::types::{
    MissionControlConfig, capture_daemon_warmup_snapshot, capture_initial_snapshot,
};
use crate::view::MissionControlView;
use gpui::{
    App, AppContext, Application, Bounds, WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use gpui_renku::WindowFlags;
use renku_kit::HaikuTheme;
use renku_mission_control::bridge;
use renku_mission_control::i18n::Catalog;
use renku_mission_control::instance::{
    ToggleAction, acquire_slide_lock, pid_file_path, running_instance_pid, toggle_acquire,
};
use renku_mission_control::shortcuts;
use renku_mission_control::snap::{SnapCommand, compute_snap_rect, usable_work_area};
use renku_mission_control::workspaces::{SwitchDirection, WorkspaceGrid};
use std::process::ExitCode;

fn is_help_requested(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| a == "-h" || a == "--help")
}

fn usage_text() -> &'static str {
    "Usage: MissionControl [OPTIONS]

RenkuOS Mission Control — live window overview, workspace switcher, and window snapping.

Options:
  -h, --help                     Show this help message and exit
      --daemon                   Start hidden as a resident background daemon
      --one-shot                 Run once and exit on dismiss (disable resident mode)
      --quit                     Quit a running resident MissionControl instance
      --keep-open                Keep the overlay open (implies --one-shot unless --daemon)
      --quick-zoom               Toggle Quick-Zoom peek on the running overlay
      --grid <COLS>x<ROWS>       Override workspace grid dimensions (up to 32 total)
      --workspace <N>            Start on 1-based workspace index N
      --switch-workspace <DIR>   Switch workspace (left, right, up, down)
      --snap <ZONE>              Snap active window (left, right, top-left, top-right,
                                 bottom-left, bottom-right, maximize, center)
      --appearance <MODE>        Force light or dark appearance (light, dark)
      --locale <CODE>            Override UI locale (en, fr, de, es, ja)
      --reduce-motion            Disable enter/exit and slide animations
      --force-overlay            Use screenshot overlay instead of live compositor zoom
      --preview-progress <0..1>  Freeze workspace slide at normalized progress
      --install-shortcuts        Install default RenkuOS keyboard shortcuts"
}

fn format_snap_error(rc: i32) -> String {
    format!(
        "Could not snap the active window (error {rc}). Ensure a resizable window is focused and window snapping is supported by the running desktop session."
    )
}

fn parse_finite_progress(raw: &str) -> Option<f32> {
    raw.parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
}

fn run_switch_workspace_cli(
    dir_arg: &str,
    force_dark: Option<bool>,
    locale_override: Option<String>,
    reduce_motion: bool,
    keep_open: bool,
    force_overlay: bool,
    preview_progress: Option<f32>,
) -> ExitCode {
    let Some(dir) = SwitchDirection::parse(dir_arg) else {
        eprintln!("Unknown direction '{dir_arg}'. Valid: left, right, up, down");
        return ExitCode::from(2);
    };

    // 1. If Mission Control Exposé overlay is currently open, glide inside it.
    if preview_progress.is_none()
        && !force_overlay
        && bridge::send_workspace_switch_to_running(dir.dx(), dir.dy())
    {
        return ExitCode::SUCCESS;
    }

    // 2. Serialize concurrent slide invocations (failing closed on symlink/IO errors)
    //    and run the zero-flash native 2D workspace slide.
    let _slide_lock = match acquire_slide_lock() {
        Ok(lock) => lock,
        Err(err) => {
            eprintln!("[RenkuMissionControl] refusing workspace slide: {err}");
            return ExitCode::FAILURE;
        }
    };
    let catalog = Catalog::from_system_locale_with_override(locale_override.as_deref());
    let ok = bridge::run_native_workspace_slide(
        dir.dx() as f32,
        dir.dy() as f32,
        catalog.tr("Workspace"),
        force_dark,
        preview_progress,
        keep_open,
        reduce_motion,
        force_overlay,
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_snap_cli(zone_arg: &str) -> ExitCode {
    let Some(cmd) = SnapCommand::parse(zone_arg) else {
        eprintln!(
            "Unknown snap zone '{zone_arg}'. Valid: left, right, top-left, top-right, bottom-left, bottom-right, maximize, center"
        );
        return ExitCode::from(2);
    };
    // Hold one process-lifetime CLI BApplication across both calls.
    let _cli_app = bridge::CliAppGuard::new();
    let metrics = bridge::query_desktop_metrics();
    let work = usable_work_area(metrics.screen, metrics.deskbar);
    let target = compute_snap_rect(cmd, work);
    match bridge::snap_active_window(target) {
        Ok(()) => ExitCode::SUCCESS,
        Err(rc) => {
            eprintln!("{}", format_snap_error(rc));
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    if is_help_requested(&args) {
        println!("{}", usage_text());
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--install-shortcuts") {
        match shortcuts::install_shortcuts() {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("{err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if let Some(pos) = args.iter().position(|a| a == "--snap") {
        let zone = args.get(pos + 1).map(String::as_str).unwrap_or("");
        return run_snap_cli(zone);
    }

    let keep_open = args.iter().any(|a| a == "--keep-open");
    let daemon_mode = args.iter().any(|a| a == "--daemon");
    let one_shot = args.iter().any(|a| a == "--one-shot") || (keep_open && !daemon_mode);
    let quit_daemon = args.iter().any(|a| a == "--quit");
    let reduce_motion = args.iter().any(|a| a == "--reduce-motion");
    let force_overlay = args.iter().any(|a| a == "--force-overlay");
    let preview_progress = args
        .iter()
        .position(|a| a == "--preview-progress")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| parse_finite_progress(v));
    let locale_override = args
        .iter()
        .position(|a| a == "--locale")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let force_dark = args
        .iter()
        .position(|a| a == "--appearance")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| match v.to_ascii_lowercase().as_str() {
            "dark" => Some(true),
            "light" => Some(false),
            _ => None,
        });

    if let Some(pos) = args.iter().position(|a| a == "--switch-workspace") {
        let dir_arg = args.get(pos + 1).map(String::as_str).unwrap_or("");
        return run_switch_workspace_cli(
            dir_arg,
            force_dark,
            locale_override,
            reduce_motion,
            keep_open,
            force_overlay,
            preview_progress,
        );
    }

    let initial_workspace = args
        .iter()
        .position(|a| a == "--workspace")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n >= 1)
        .map(|n| n - 1);
    let grid_override = args
        .iter()
        .position(|a| a == "--grid")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| WorkspaceGrid::parse(s));

    let pid_path = pid_file_path();

    if quit_daemon {
        if let Some(existing_pid) = running_instance_pid(&pid_path) {
            if !bridge::send_quit_to_running(Some(existing_pid)) {
                let _ = renku_mission_control::instance::dismiss_if_running(&pid_path);
            }
        } else {
            let _ = bridge::send_quit_to_running(None);
        }
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--quick-zoom") {
        let sent = bridge::send_quick_zoom_to_running(running_instance_pid(&pid_path));
        return if sent {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    if daemon_mode && running_instance_pid(&pid_path).is_some() {
        return ExitCode::SUCCESS;
    }

    // Prefer smooth animated IPC toggle ('MCtg') targeting the verified
    // overlay.pid team over SIGTERM so F3 / Ctrl+Up wakes or dismisses a
    // resident daemon instantaneously with zero cold-start latency.
    if let Some(existing_pid) = running_instance_pid(&pid_path)
        && bridge::send_dismiss_to_running(Some(existing_pid))
    {
        return ExitCode::SUCCESS;
    }

    let (action, _guard) = toggle_acquire(pid_path);
    match action {
        ToggleAction::ClosedExisting => return ExitCode::SUCCESS,
        ToggleAction::Failed => {
            eprintln!("[RenkuMissionControl] failed to acquire instance lock safely.");
            return ExitCode::FAILURE;
        }
        ToggleAction::Run => {}
    }

    let resident_mode = !one_shot;
    let start_hidden = daemon_mode;

    let platform = match gpui_renku::RenkuPlatform::new("application/x-vnd.RenkuOS-MissionControl")
    {
        Ok(p) => p,
        Err(err) => {
            eprintln!("[RenkuMissionControl] failed to initialize RenkuPlatform: {err}");
            return ExitCode::FAILURE;
        }
    };
    let platform_for_run = platform.clone();
    let app = Application::with_platform(platform);
    app.run(move |cx: &mut App| {
        cx.set_reduce_motion(reduce_motion);
        let theme = HaikuTheme::from_system();
        let catalog = Catalog::from_system_locale_with_override(locale_override.as_deref());

        // Use compositor-native live window zoom when app_server supports
        // AS_SET_WINDOW_TRANSFORMS (unless --force-overlay requests preview mode).
        let live_compositor_zoom = !force_overlay && bridge::has_window_transforms();

        // Capture live window previews BEFORE our fullscreen overlay opens
        // (or zero-screenshot metadata only when using live compositor zoom).
        let snapshot = if start_hidden {
            capture_daemon_warmup_snapshot(grid_override, initial_workspace, live_compositor_zoom)
        } else {
            capture_initial_snapshot(grid_override, initial_workspace, live_compositor_zoom)
        };
        let screen = snapshot.metrics.screen;

        // Pin Mission Control across ALL workspaces as a borderless floating
        // overlay with hardware-scaled HiDPI backing (`SCALED_BACKING` renders
        // 1440x900 on 2880x1800 Retina = 4x fewer pixels, GPU-scaled 2x by
        // app_server/venus_display while keeping native BWindow coordinates 1:1).
        // When `live_compositor_zoom` is active, mark the overlay TRANSPARENT
        // so the real desktop wallpaper and live compositor-zoomed windows
        // shine directly beneath our GPUI workspace strip and title pills.
        let mut mc_flags_bits = WindowFlags::BORDERLESS.0
            | WindowFlags::FLOATING.0
            | WindowFlags::ALL_WORKSPACES.0
            | WindowFlags::MATCH_SCREEN.0
            | WindowFlags::SCALED_BACKING.0;
        if live_compositor_zoom {
            mc_flags_bits |= WindowFlags::TRANSPARENT.0;
        }
        if start_hidden {
            mc_flags_bits |= WindowFlags::START_HIDDEN.0;
        }
        let mc_flags = WindowFlags(mc_flags_bits);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(screen.w), px(screen.h)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            ..Default::default()
        };

        let platform_for_view = platform_for_run.clone();
        let open_task = platform_for_run.open_window_with_flags(
            mc_flags,
            options,
            cx,
            move |window, cx| {
                let entity = cx.new(|cx| {
                    MissionControlView::new(
                        snapshot,
                        theme,
                        catalog,
                        MissionControlConfig {
                            platform: platform_for_view,
                            force_dark,
                            reduce_motion,
                            initial_workspace,
                            grid_override,
                            resident_mode,
                            start_hidden,
                            live_compositor_zoom,
                        },
                        window,
                        cx,
                    )
                });
                // Synchronously join LiveRefreshWorker & release native
                // resources BEFORE BApplication shuts down.
                let entity_for_quit = entity.clone();
                cx.on_app_quit(move |cx| {
                    entity_for_quit.update(cx, |v, _| v.shutdown_native_resources());
                    async {}
                })
                .detach();
                entity
            },
        );
        cx.spawn(async move |cx| {
            if let Err(err) = open_task.await {
                eprintln!("[RenkuMissionControl] MissionControlView open_window failed: {err:#}");
                bridge::keep_window_previews(false);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_progress_parser_rejects_nan_and_infinity() {
        assert_eq!(parse_finite_progress("0.45"), Some(0.45));
        assert_eq!(parse_finite_progress("-1.0"), Some(0.0));
        assert_eq!(parse_finite_progress("5.0"), Some(1.0));
        assert_eq!(parse_finite_progress("NaN"), None);
        assert_eq!(parse_finite_progress("inf"), None);
        assert_eq!(parse_finite_progress("-inf"), None);
    }

    #[test]
    fn help_flag_parsing_handles_short_and_long_forms_and_usage_is_concise() {
        let mk = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(is_help_requested(&mk(&["MissionControl", "--help"])));
        assert!(is_help_requested(&mk(&["MissionControl", "-h"])));
        assert!(is_help_requested(&mk(&["MissionControl", "--daemon", "-h"])));
        assert!(!is_help_requested(&mk(&["MissionControl"])));
        assert!(!is_help_requested(&mk(&["MissionControl", "--daemon"])));
        // argv[0] alone must never trigger help even if strangely named.
        assert!(!is_help_requested(&mk(&["--help"])));

        let help = usage_text();
        assert!(help.contains("Usage: MissionControl"));
        assert!(help.contains("--help"));
        assert!(help.contains("--snap"));
        assert!(help.contains("--switch-workspace"));
        assert!(help.contains("--locale"));
    }

    #[test]
    fn snap_error_message_uses_plain_language_without_internal_opcodes() {
        let msg = format_snap_error(-2147483648);
        assert!(!msg.contains("AS_SNAP_WINDOW_BY_TOKEN"));
        assert!(!msg.contains("app_server"));
        assert!(msg.contains("resizable window"));
    }
}
