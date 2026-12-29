// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Native `shortcuts_settings` registration for Mission Control (`F3`, `Ctrl+Up`)
//! and keyboard window snapping (`Ctrl+Alt+Left/Right/Up/Down`).

#![forbid(unsafe_code)]

use crate::{bridge, instance};
use std::path::Path;

pub const DEFAULT_SHORTCUTS_PATH: &str = "/boot/home/config/settings/shortcuts_settings";

// Verified against RenkuOS/Haiku `src/data/keymaps/US-International.keymap`:
pub const HAIKU_KEY_F3: u32 = 0x04;
pub const HAIKU_KEY_UP: u32 = 0x57;
pub const HAIKU_KEY_LEFT: u32 = 0x61;
pub const HAIKU_KEY_DOWN: u32 = 0x62;
pub const HAIKU_KEY_RIGHT: u32 = 0x63;

pub const HAIKU_MOD_SHIFT: u32 = 0x01;
pub const HAIKU_MOD_COMMAND: u32 = 0x02;
pub const HAIKU_MOD_CONTROL: u32 = 0x04;
pub const HAIKU_MOD_OPTION: u32 = 0x40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub display_keys: &'static str,
    pub command_display: String,
    pub argv: Vec<String>,
    pub match_substr: String,
    pub key_code: u32,
    pub required_mods: u32,
    pub forbidden_mods: u32,
}

pub fn resolve_binary(system_path: &str, user_path: &str) -> String {
    if Path::new(user_path).exists() {
        return user_path.to_string();
    }
    if Path::new(system_path).exists() {
        return system_path.to_string();
    }
    system_path.to_string()
}

pub fn resolve_toggle_binary(
    system_toggle_path: &str,
    user_toggle_path: &str,
    app_fallback: &str,
) -> String {
    if Path::new(user_toggle_path).exists() {
        return user_toggle_path.to_string();
    }
    if Path::new(system_toggle_path).exists() {
        return system_toggle_path.to_string();
    }
    app_fallback.to_string()
}

pub fn default_mission_control_shortcuts(bin_path: &str) -> Vec<ShortcutBinding> {
    default_mission_control_shortcuts_with_toggle(bin_path, bin_path)
}

pub fn default_mission_control_shortcuts_with_toggle(
    bin_path: &str,
    toggle_bin: &str,
) -> Vec<ShortcutBinding> {
    let snap_req = HAIKU_MOD_CONTROL | HAIKU_MOD_COMMAND;
    let snap_forb = HAIKU_MOD_SHIFT | HAIKU_MOD_OPTION;

    vec![
        ShortcutBinding {
            display_keys: "F3",
            command_display: format!("{bin_path} --toggle-f3"),
            argv: vec![toggle_bin.to_string()],
            match_substr: "MissionControl --toggle-f3".to_string(),
            key_code: HAIKU_KEY_F3,
            required_mods: 0,
            forbidden_mods: HAIKU_MOD_SHIFT | HAIKU_MOD_CONTROL | HAIKU_MOD_COMMAND | HAIKU_MOD_OPTION,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Up",
            command_display: format!("{bin_path} --toggle-ctrl-up"),
            argv: vec![toggle_bin.to_string()],
            match_substr: "MissionControl --toggle-ctrl-up".to_string(),
            key_code: HAIKU_KEY_UP,
            required_mods: HAIKU_MOD_CONTROL,
            forbidden_mods: HAIKU_MOD_SHIFT | HAIKU_MOD_COMMAND | HAIKU_MOD_OPTION,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Left",
            command_display: format!("{bin_path} --switch-workspace left"),
            argv: vec![
                bin_path.to_string(),
                "--switch-workspace".to_string(),
                "left".to_string(),
            ],
            match_substr: "MissionControl --switch-workspace left".to_string(),
            key_code: HAIKU_KEY_LEFT,
            required_mods: HAIKU_MOD_CONTROL,
            forbidden_mods: HAIKU_MOD_SHIFT | HAIKU_MOD_COMMAND | HAIKU_MOD_OPTION,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Right",
            command_display: format!("{bin_path} --switch-workspace right"),
            argv: vec![
                bin_path.to_string(),
                "--switch-workspace".to_string(),
                "right".to_string(),
            ],
            match_substr: "MissionControl --switch-workspace right".to_string(),
            key_code: HAIKU_KEY_RIGHT,
            required_mods: HAIKU_MOD_CONTROL,
            forbidden_mods: HAIKU_MOD_SHIFT | HAIKU_MOD_COMMAND | HAIKU_MOD_OPTION,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Alt+Left",
            command_display: format!("{bin_path} --snap left"),
            argv: vec![bin_path.to_string(), "--snap".to_string(), "left".to_string()],
            match_substr: "MissionControl --snap left".to_string(),
            key_code: HAIKU_KEY_LEFT,
            required_mods: snap_req,
            forbidden_mods: snap_forb,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Alt+Right",
            command_display: format!("{bin_path} --snap right"),
            argv: vec![bin_path.to_string(), "--snap".to_string(), "right".to_string()],
            match_substr: "MissionControl --snap right".to_string(),
            key_code: HAIKU_KEY_RIGHT,
            required_mods: snap_req,
            forbidden_mods: snap_forb,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Alt+Up",
            command_display: format!("{bin_path} --snap maximize"),
            argv: vec![bin_path.to_string(), "--snap".to_string(), "maximize".to_string()],
            match_substr: "MissionControl --snap maximize".to_string(),
            key_code: HAIKU_KEY_UP,
            required_mods: snap_req,
            forbidden_mods: snap_forb,
        },
        ShortcutBinding {
            display_keys: "Ctrl+Alt+Down",
            command_display: format!("{bin_path} --snap center"),
            argv: vec![bin_path.to_string(), "--snap".to_string(), "center".to_string()],
            match_substr: "MissionControl --snap center".to_string(),
            key_code: HAIKU_KEY_DOWN,
            required_mods: snap_req,
            forbidden_mods: snap_forb,
        },
    ]
}

pub fn install_shortcuts() -> Result<Vec<String>, String> {
    let home = renku_kit::user_home_dir("/boot/home");
    let user_bin = home.join("config/apps/MissionControl");
    let user_toggle = home.join("config/bin/mc-toggle");
    let shortcuts_path = home.join("config/settings/shortcuts_settings");
    let shortcuts_path_str = shortcuts_path.to_string_lossy().into_owned();
    let bin = resolve_binary(
        "/boot/system/apps/MissionControl",
        &user_bin.to_string_lossy(),
    );
    let toggle_bin = resolve_toggle_binary(
        "/boot/system/bin/mc-toggle",
        &user_toggle.to_string_lossy(),
        &bin,
    );
    let bindings = default_mission_control_shortcuts_with_toggle(&bin, &toggle_bin);
    let mut out = Vec::with_capacity(bindings.len());
    // Hold one serialized O_NOFOLLOW/0600 lock around the shortcuts_settings
    // batch update, failing closed on symlink/IO errors (MC-H2) and unlocking
    // explicitly on every exit path (MC-L10).
    struct BatchLockGuard(std::fs::File);
    impl Drop for BatchLockGuard {
        fn drop(&mut self) {
            let _ = self.0.unlock();
        }
    }
    let lock_path = home.join("config/cache/RenkuMissionControl/shortcuts.lock");
    let batch_lock = instance::open_lock_file(&lock_path)
        .map_err(|e| format!("failed to open shortcuts lock {}: {e}", lock_path.display()))?;
    batch_lock
        .lock()
        .map_err(|e| format!("failed to lock shortcuts file {}: {e}", lock_path.display()))?;
    let _batch_lock_guard = BatchLockGuard(batch_lock);

    for b in bindings {
        let argv_refs: Vec<&str> = b.argv.iter().map(String::as_str).collect();
        if bridge::install_global_shortcut(
            &shortcuts_path_str,
            &b.command_display,
            &argv_refs,
            &b.match_substr,
            b.key_code,
            b.required_mods,
            b.forbidden_mods,
        ) {
            out.push(format!(
                "Installed {} -> {}",
                b.display_keys,
                b.argv.join(" ")
            ));
        } else if cfg!(not(target_os = "haiku")) {
            out.push(format!(
                "Dry-run: would bind {} -> {}",
                b.display_keys,
                b.argv.join(" ")
            ));
        } else {
            return Err(format!("Failed to install shortcut {}", b.display_keys));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_f3_ctrl_up_workspace_switch_and_four_snap_shortcuts_with_disjoint_modifiers() {
        let bindings = default_mission_control_shortcuts("/boot/system/apps/MissionControl");
        assert_eq!(bindings.len(), 8);
        for b in &bindings {
            assert_eq!(b.required_mods & b.forbidden_mods, 0, "overlap on {}", b.display_keys);
            assert!(!b.argv.is_empty());
        }
        assert_eq!(bindings[0].display_keys, "F3");
        assert_eq!(bindings[0].key_code, HAIKU_KEY_F3);
        assert_eq!(bindings[0].required_mods, 0);

        assert_eq!(bindings[1].display_keys, "Ctrl+Up");
        assert_eq!(bindings[1].key_code, HAIKU_KEY_UP);
        assert_eq!(bindings[1].required_mods, HAIKU_MOD_CONTROL);

        assert_eq!(bindings[2].display_keys, "Ctrl+Left");
        assert_eq!(bindings[2].key_code, HAIKU_KEY_LEFT);
        assert_eq!(bindings[2].required_mods, HAIKU_MOD_CONTROL);
        assert_eq!(
            bindings[2].argv,
            vec!["/boot/system/apps/MissionControl", "--switch-workspace", "left"]
        );

        assert_eq!(bindings[3].display_keys, "Ctrl+Right");
        assert_eq!(bindings[3].key_code, HAIKU_KEY_RIGHT);
        assert_eq!(bindings[3].required_mods, HAIKU_MOD_CONTROL);
        assert_eq!(
            bindings[3].argv,
            vec!["/boot/system/apps/MissionControl", "--switch-workspace", "right"]
        );

        assert_eq!(bindings[4].display_keys, "Ctrl+Alt+Left");
        assert_eq!(
            bindings[4].argv,
            vec!["/boot/system/apps/MissionControl", "--snap", "left"]
        );
    }

    #[test]
    fn f3_and_ctrl_up_use_mc_toggle_while_preserving_replace_match_substr() {
        let bindings = default_mission_control_shortcuts_with_toggle(
            "/boot/system/apps/MissionControl",
            "/boot/system/bin/mc-toggle",
        );
        assert_eq!(bindings[0].argv, vec!["/boot/system/bin/mc-toggle"]);
        assert_eq!(bindings[0].match_substr, "MissionControl --toggle-f3");
        assert_eq!(bindings[1].argv, vec!["/boot/system/bin/mc-toggle"]);
        assert_eq!(bindings[1].match_substr, "MissionControl --toggle-ctrl-up");
        // Workspace switch & snap stay on full MissionControl binary
        assert_eq!(bindings[2].argv[0], "/boot/system/apps/MissionControl");
        assert_eq!(bindings[4].argv[0], "/boot/system/apps/MissionControl");

        // Fallback when neither system nor user mc-toggle exists returns app_fallback
        let fallback = resolve_toggle_binary(
            "/nonexistent/system/bin/mc-toggle",
            "/nonexistent/user/bin/mc-toggle",
            "/boot/system/apps/MissionControl",
        );
        assert_eq!(fallback, "/boot/system/apps/MissionControl");
    }
}
