// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Hardened single-instance toggle lock (`0600` / `0700` / `O_NOFOLLOW` /
//! kernel `File::lock()`) so rapid `F3`, `Ctrl+Up`, and 4-finger swipes
//! serialize atomically without spawning duplicate overlays or signaling
//! unrelated processes.

use renku_kit::{atomic_write_private, create_private_dir_all, read_bounded_file_nofollow, user_home_dir};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct FileUnlockGuard(File);

impl Drop for FileUnlockGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Debug)]
pub struct InstanceLock {
    path: PathBuf,
    hold_file: Option<File>,
}

/// Exclusive serialization lock for native workspace slide transitions so rapid
/// `Ctrl+Arrow` presses run sequentially without racing Deskbar hide/show or
/// overlapping overlay windows.
#[derive(Debug)]
pub struct SlideLock {
    file: File,
}

impl Drop for SlideLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleAction {
    Run,
    ClosedExisting,
    Failed,
}

fn cache_dir() -> PathBuf {
    user_home_dir("/boot/home").join("config/cache/RenkuMissionControl")
}

pub fn pid_file_path() -> PathBuf {
    cache_dir().join("overlay.pid")
}

pub fn slide_lock_path() -> PathBuf {
    cache_dir().join("slide.lock")
}

pub fn acquire_slide_lock() -> Result<SlideLock, String> {
    let path = slide_lock_path();
    let file = open_lock_file(&path)
        .map_err(|e| format!("failed to open slide lock {}: {e}", path.display()))?;
    file.lock()
        .map_err(|e| format!("failed to acquire slide lock {}: {e}", path.display()))?;
    Ok(SlideLock { file })
}

/// Reads the verified PID of a running Mission Control Exposé instance, if any.
pub fn running_instance_pid(path: &Path) -> Option<i32> {
    running_instance_pid_with(path, is_live_mission_control_pid)
}

pub fn running_instance_pid_with(path: &Path, is_owner_alive: impl Fn(i32) -> bool) -> Option<i32> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let raw = read_bounded_file_nofollow(path, 32).ok()?;
    let pid = raw.trim().parse::<i32>().ok()?;
    let my_pid = std::process::id() as i32;
    if pid > 10 && pid != my_pid && is_owner_alive(pid) {
        Some(pid)
    } else {
        None
    }
}

pub fn is_other_instance_running(path: &Path) -> bool {
    running_instance_pid(path).is_some()
}

pub fn is_other_instance_running_with(path: &Path, is_owner_alive: impl Fn(i32) -> bool) -> bool {
    running_instance_pid_with(path, is_owner_alive).is_some()
}

pub fn dismiss_if_running(path: &Path) -> bool {
    dismiss_if_running_with(path, is_live_mission_control_pid, send_term)
}

pub fn dismiss_if_running_with(
    path: &Path,
    is_owner_alive: impl Fn(i32) -> bool,
    terminate: impl Fn(i32),
) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let Ok(raw) = read_bounded_file_nofollow(path, 32) else {
        return false;
    };
    let Ok(pid) = raw.trim().parse::<i32>() else {
        let _ = fs::remove_file(path);
        return false;
    };
    let my_pid = std::process::id() as i32;
    if pid <= 10 || pid == my_pid {
        let _ = fs::remove_file(path);
        return false;
    }
    if is_owner_alive(pid) {
        terminate(pid);
        // Wait briefly for the dismissed process to exit cleanly before unlinking.
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline && is_owner_alive(pid) {
            std::thread::sleep(Duration::from_millis(15));
        }
        let _ = fs::remove_file(path);
        return true;
    }
    let _ = fs::remove_file(path);
    false
}

pub fn toggle_acquire(path: PathBuf) -> (ToggleAction, Option<InstanceLock>) {
    toggle_acquire_with(path, is_live_mission_control_pid, send_term)
}

pub fn toggle_acquire_with(
    path: PathBuf,
    is_owner_alive: impl Fn(i32) -> bool,
    terminate: impl Fn(i32),
) -> (ToggleAction, Option<InstanceLock>) {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = create_private_dir_all(parent);
    }
    // Serialize rapid concurrent F3/Ctrl+Up launches using a sibling O_NOFOLLOW flock file.
    let mutex_path = path.with_extension("mutex");
    let Ok(mutex_file) = open_lock_file(&mutex_path) else {
        return (ToggleAction::Failed, None);
    };
    if mutex_file.lock().is_err() {
        return (ToggleAction::Failed, None);
    }
    let _mutex_guard = FileUnlockGuard(mutex_file);

    if dismiss_if_running_with(&path, is_owner_alive, terminate) {
        return (ToggleAction::ClosedExisting, None);
    }

    if let Ok(meta) = fs::symlink_metadata(&path)
        && !meta.file_type().is_file()
    {
        return (ToggleAction::Failed, None);
    }

    // Hold a long-lived kernel try_lock() for the full lifetime of `InstanceLock`
    // so a concurrent peer can never run simultaneously even if the PID file is stale.
    let hold_path = path.with_extension("lock");
    let Ok(hold_file) = open_lock_file(&hold_path) else {
        return (ToggleAction::Failed, None);
    };
    match hold_file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return (ToggleAction::ClosedExisting, None);
        }
        Err(TryLockError::Error(err)) => {
            eprintln!(
                "[RenkuMissionControl] lock error on {}: {err}",
                hold_path.display()
            );
            return (ToggleAction::Failed, None);
        }
    }

    let pid_text = format!("{}\n", std::process::id());
    if atomic_write_private(&path, pid_text.as_bytes()).is_ok() {
        (
            ToggleAction::Run,
            Some(InstanceLock {
                path,
                hold_file: Some(hold_file),
            }),
        )
    } else {
        let _ = hold_file.unlock();
        (ToggleAction::Failed, None)
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // Serialize PID-file cleanup and hold_file unlock under `overlay.mutex`
        // so concurrent launches never race between unlink and re-acquire (MC-H1).
        let mutex_path = self.path.with_extension("mutex");
        let _mutex_guard = open_lock_file(&mutex_path).ok().and_then(|f| {
            f.lock().ok()?;
            Some(FileUnlockGuard(f))
        });
        if let Ok(raw) = read_bounded_file_nofollow(&self.path, 32)
            && raw.trim().parse::<u32>().ok() == Some(std::process::id())
        {
            let _ = fs::remove_file(&self.path);
        }
        if let Some(hold) = self.hold_file.take() {
            let _ = hold.unlock();
        }
    }
}

pub(crate) fn open_lock_file(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        create_private_dir_all(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = opts.open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "lock path is not a regular file",
        ));
    }
    Ok(f)
}

fn is_live_mission_control_pid(pid: i32) -> bool {
    process_alive(pid) && crate::bridge::is_team_mission_control(pid)
}

fn process_alive(pid: i32) -> bool {
    if pid <= 10 {
        return false;
    }
    // SAFETY: kill(pid, 0) checks liveness without sending a signal.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn send_term(pid: i32) {
    if pid > 10 {
        // SAFETY: terminates our own user-owned Mission Control instance on toggle.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn toggle_acquire_ignores_unrelated_live_pid_and_terminates_live_mission_control() {
        let dir = std::env::temp_dir().join(format!("renku-mc-foreign-{}", std::process::id()));
        let path = dir.join("overlay.pid");
        let _ = fs::create_dir_all(&dir);

        // Recycled / unrelated live PID (e.g. Deskbar) must NEVER be signaled or block startup.
        fs::write(&path, "42424\n").unwrap();
        let signaled = Cell::new(0i32);
        assert!(!is_other_instance_running_with(&path, |_| false));
        let (act, guard) = toggle_acquire_with(path.clone(), |_| false, |p| signaled.set(p));
        assert_eq!(act, ToggleAction::Run);
        assert_eq!(signaled.get(), 0);
        assert!(guard.is_some());
        drop(guard);

        // Verified live Mission Control PID must be toggled closed.
        fs::write(&path, "42425\n").unwrap();
        assert!(is_other_instance_running_with(&path, |p| p == 42425));
        let alive = Cell::new(true);
        let (act2, guard2) = toggle_acquire_with(
            path.clone(),
            |p| p == 42425 && alive.get(),
            |p| {
                signaled.set(p);
                alive.set(false);
            },
        );
        assert_eq!(act2, ToggleAction::ClosedExisting);
        assert_eq!(signaled.get(), 42425);
        assert!(guard2.is_none());
        assert!(!path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn acquires_and_cleans_up_pid_file_and_blocks_symlink_overwrite() {
        let dir = std::env::temp_dir().join(format!("renku-mc-inst-{}", std::process::id()));
        let path = dir.join("overlay.pid");
        let _ = fs::create_dir_all(&dir);

        fs::write(&path, "1\n").unwrap();
        let (act, guard) = toggle_acquire(path.clone());
        assert_eq!(act, ToggleAction::Run);
        assert!(guard.is_some());
        assert!(path.exists());
        // Second concurrent acquire while hold_file is locked must return ClosedExisting
        let (dup_act, dup_guard) = toggle_acquire_with(path.clone(), |_| false, |_| {});
        assert_eq!(dup_act, ToggleAction::ClosedExisting);
        assert!(dup_guard.is_none());
        drop(guard);
        assert!(!path.exists());
        // After drop (serialized unlock under overlay.mutex), re-acquire succeeds immediately
        let (re_act, re_guard) = toggle_acquire(path.clone());
        assert_eq!(re_act, ToggleAction::Run);
        drop(re_guard);
        assert!(!path.exists());

        #[cfg(unix)]
        {
            let victim = dir.join("victim.txt");
            let link = dir.join("symlink.pid");
            fs::write(&victim, "untouched\n").unwrap();
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            assert!(!is_other_instance_running(&link));
            assert!(!dismiss_if_running(&link));
            let (sym_act, sym_guard) = toggle_acquire(link.clone());
            assert_eq!(sym_act, ToggleAction::Failed);
            assert!(sym_guard.is_none());
            assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched\n");

            // Missing file, own PID, and system PID <= 10 are not "other" instances.
            assert!(!is_other_instance_running(&dir.join("missing.pid")));
            fs::write(&path, format!("{}\n", std::process::id())).unwrap();
            assert!(!is_other_instance_running(&path));
            fs::write(&path, "1\n").unwrap();
            assert!(!is_other_instance_running(&path));

            // Verified other PID is detected without signaling it.
            fs::write(&path, "54321\n").unwrap();
            assert!(is_other_instance_running_with(&path, |p| p == 54321));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pid_file_path_is_private_and_non_haiku_identity_rejects_unrelated_process() {
        let p = pid_file_path();
        assert!(
            !p.starts_with("/tmp"),
            "pid_file_path must not live in world-writable /tmp: {}",
            p.display()
        );
        #[cfg(target_os = "linux")]
        {
            assert!(!crate::bridge::is_team_mission_control(1));
        }
    }
}
