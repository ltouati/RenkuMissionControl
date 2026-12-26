// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Hardened single-instance toggle lock (`0600` / `O_NOFOLLOW`) so `F3`,
//! `Ctrl+Up`, and 4-finger swipe up toggle Mission Control cleanly.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct InstanceLock {
    path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleAction {
    Run,
    ClosedExisting,
}

pub fn pid_file_path() -> PathBuf {
    if cfg!(target_os = "haiku") {
        PathBuf::from("/boot/home/config/cache/RenkuMissionControl/overlay.pid")
    } else {
        std::env::temp_dir().join("RenkuMissionControl/overlay.pid")
    }
}

pub fn is_other_instance_running(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let Ok(raw) = read_pid_file(path) else {
        return false;
    };
    let Ok(pid) = raw.trim().parse::<i32>() else {
        return false;
    };
    let my_pid = std::process::id() as i32;
    pid > 10 && pid != my_pid && process_alive(pid)
}

pub fn dismiss_if_running(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let Ok(raw) = read_pid_file(path) else {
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
    if process_alive(pid) {
        send_term(pid);
        let _ = fs::remove_file(path);
        return true;
    }
    let _ = fs::remove_file(path);
    false
}

pub fn toggle_acquire(path: PathBuf) -> (ToggleAction, Option<InstanceLock>) {
    if dismiss_if_running(&path) {
        return (ToggleAction::ClosedExisting, None);
    }
    if let Some(parent) = path.parent() {
        create_private_dir(parent);
    }
    let pid_text = format!("{}\n", std::process::id());
    if write_pid_file(&path, &pid_text).is_ok() {
        (ToggleAction::Run, Some(InstanceLock { path }))
    } else {
        (ToggleAction::Run, None)
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if let Ok(raw) = read_pid_file(&self.path)
            && raw.trim().parse::<u32>().ok() == Some(std::process::id())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn create_private_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
    }
    #[cfg(not(unix))]
    {
        let _ = fs::create_dir_all(dir);
    }
}

fn read_pid_file(path: &Path) -> std::io::Result<String> {
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let mut buf = String::new();
        f.take(32).read_to_string(&mut buf)?;
        Ok(buf)
    }
    #[cfg(not(unix))]
    {
        fs::read_to_string(path)
    }
}

fn write_pid_file(path: &Path, contents: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        f.write_all(contents.as_bytes())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, contents)
    }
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
        drop(guard);
        assert!(!path.exists());

        #[cfg(unix)]
        {
            let victim = dir.join("victim.txt");
            let link = dir.join("symlink.pid");
            fs::write(&victim, "untouched\n").unwrap();
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            assert!(!is_other_instance_running(&link));
            assert!(!dismiss_if_running(&link));
            assert!(write_pid_file(&link, "12345\n").is_err());
            assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched\n");

            // Missing file, own PID, and system PID <= 10 are not "other" instances.
            assert!(!is_other_instance_running(&dir.join("missing.pid")));
            fs::write(&path, format!("{}\n", std::process::id())).unwrap();
            assert!(!is_other_instance_running(&path));
            fs::write(&path, "1\n").unwrap();
            assert!(!is_other_instance_running(&path));

            // Another live PID (> 10, != self) is detected without signaling it.
            // SAFETY: getppid() is a pure read-only POSIX query.
            let ppid = unsafe { libc::getppid() };
            if ppid > 10 && ppid != std::process::id() as i32 {
                fs::write(&path, format!("{ppid}\n")).unwrap();
                assert!(is_other_instance_running(&path));
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
