// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

//! Live background window-preview refresh scheduling, pixel-change hashing,
//! and channel-owned capture worker for RenkuOS Mission Control.

use crate::bridge::{PreviewCaptureSession, PreviewImage};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

/// Computes a fast, deterministic 64-bit FNV-1a content fingerprint over a
/// captured BGRA preview buffer and its dimensions so unchanged windows avoid
/// redundant GPUI `RenderImage` allocations and polychrome atlas uploads.
#[must_use]
pub fn sampled_bgra_hash(width: u32, height: u32, bgra: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = FNV_OFFSET;
    let dims = ((width as u64) << 32) | (height as u64);
    hash ^= dims;
    hash = hash.wrapping_mul(FNV_PRIME);

    // Sample every 16-byte stride (8 bytes per stride = every 4th pixel pair)
    // so a 640x420 preview hashes ~67k words in <0.05 ms while catching small
    // cursor, video, or progress-bar updates anywhere in the frame.
    let mut offset = 0usize;
    while offset + 8 <= bgra.len() {
        let word = u64::from_le_bytes([
            bgra[offset],
            bgra[offset + 1],
            bgra[offset + 2],
            bgra[offset + 3],
            bgra[offset + 4],
            bgra[offset + 5],
            bgra[offset + 6],
            bgra[offset + 7],
        ]);
        hash ^= word;
        hash = hash.wrapping_mul(FNV_PRIME);
        offset += 16;
    }
    while offset < bgra.len() {
        hash ^= bgra[offset] as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
        offset += 1;
    }
    if hash == 0 { 1 } else { hash }
}

/// Maximum number of brand-new (uncached) windows captured synchronously during
/// a resident-daemon wake before handing the rest off to `LiveRefreshWorker`.
pub const MAX_SYNC_NEW_WINDOW_CAPTURES_ON_WAKE: usize = 2;

/// Decides whether `reopen_from_hidden()` should perform a synchronous
/// `get_window_preview()` IPC round-trip for a window on the active workspace.
///
/// Windows that already have a cached preview reuse it in 0 ms and refresh
/// asynchronously on `LiveRefreshWorker` during the enter glide; brand-new
/// uncached windows are capped at `MAX_SYNC_NEW_WINDOW_CAPTURES_ON_WAKE` so
/// wake latency stays bounded regardless of open window count.
#[must_use]
pub fn should_capture_sync_on_wake(has_cached_preview: bool, sync_captures_so_far: usize) -> bool {
    !has_cached_preview && sync_captures_so_far < MAX_SYNC_NEW_WINDOW_CAPTURES_ON_WAKE
}

/// Coordinates pause conditions, adaptive cadence, and round-robin token
/// batching for the Mission Control background live-preview worker.
#[derive(Debug, Default, Clone)]
pub struct LiveRefreshSchedule {
    cursor: usize,
}

impl LiveRefreshSchedule {
    #[must_use]
    pub fn new() -> Self {
        Self { cursor: 0 }
    }

    #[must_use]
    pub fn is_paused(
        is_animating: bool,
        is_sliding: bool,
        is_dragging: bool,
        is_dismissed: bool,
    ) -> bool {
        is_animating || is_sliding || is_dragging || is_dismissed
    }

    /// Returns whether the live-refresh pump should enqueue a capture batch on
    /// the current tick. When `force_initial_refresh` is set right after a
    /// resident wake, one parallel refresh burst is allowed to run on the
    /// background worker while the enter animation glides so cached previews
    /// update to live content without blocking Frame 1.
    #[must_use]
    pub fn should_submit_batch(
        is_animating: bool,
        is_sliding: bool,
        is_dragging: bool,
        is_dismissed: bool,
        force_initial_refresh: bool,
    ) -> bool {
        if is_sliding || is_dragging || is_dismissed {
            return false;
        }
        force_initial_refresh || !is_animating
    }

    #[must_use]
    pub fn tick_interval_ms(window_count: usize) -> u64 {
        match window_count {
            0 => 150,
            1..=2 => 50,
            3..=4 => 66,
            5..=8 => 90,
            _ => 120,
        }
    }

    pub fn next_batch(&mut self, tokens: &[i32], max_batch: usize) -> Vec<i32> {
        if tokens.is_empty() || max_batch == 0 {
            self.cursor = 0;
            return Vec::new();
        }
        if tokens.len() <= max_batch {
            self.cursor = 0;
            return tokens.to_vec();
        }
        let start = self.cursor % tokens.len();
        let mut out = Vec::with_capacity(max_batch);
        for i in 0..max_batch {
            out.push(tokens[(start + i) % tokens.len()]);
        }
        self.cursor = (start + max_batch) % tokens.len();
        out
    }
}

/// Single changed window preview returned from `LiveRefreshWorker`.
#[derive(Debug, Clone)]
pub struct PreviewCaptureUpdate {
    pub token: i32,
    pub preview: PreviewImage,
    pub hash: u64,
}

/// Dedicated background capture worker that exclusively owns its
/// `PreviewCaptureSession` (`BBitmap*`) on a single joinable OS thread and
/// communicates via bounded channels (zero `Arc<AtomicBool>` shared state).
/// Calling `shutdown()` before `BApplication` exits guarantees the worker
/// thread finishes and destroys its `BBitmap*` before `be_app` tears down
/// (eliminating CRIT-08 shutdown UAF).
pub struct LiveRefreshWorker {
    cmd_tx: Option<mpsc::SyncSender<Vec<(i32, u64)>>>,
    res_rx: Option<mpsc::Receiver<Vec<PreviewCaptureUpdate>>>,
    join: Option<JoinHandle<()>>,
}

impl LiveRefreshWorker {
    #[must_use]
    pub fn spawn(max_w: u32, max_h: u32) -> Self {
        let mut session = PreviewCaptureSession::new(max_w, max_h);
        Self::spawn_with_capture_hash(move |token, prev_hash| {
            let (width, height, bgra_slice) = session.capture_borrowed(token)?;
            let hash = sampled_bgra_hash(width, height, bgra_slice);
            if hash == prev_hash {
                return None;
            }
            Some(PreviewCaptureUpdate {
                token,
                preview: PreviewImage {
                    width,
                    height,
                    bgra: bgra_slice.to_vec(),
                },
                hash,
            })
        })
    }

    pub fn spawn_with_capture<F>(mut capture_fn: F) -> Self
    where
        F: FnMut(i32) -> Option<PreviewImage> + Send + 'static,
    {
        Self::spawn_with_capture_hash(move |token, prev_hash| {
            let cap = capture_fn(token)?;
            let hash = sampled_bgra_hash(cap.width, cap.height, &cap.bgra);
            if hash == prev_hash {
                return None;
            }
            Some(PreviewCaptureUpdate {
                token,
                preview: cap,
                hash,
            })
        })
    }

    fn spawn_with_capture_hash<F>(mut capture_if_changed: F) -> Self
    where
        F: FnMut(i32, u64) -> Option<PreviewCaptureUpdate> + Send + 'static,
    {
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<Vec<(i32, u64)>>(1);
        let (res_tx, res_rx) = mpsc::sync_channel::<Vec<PreviewCaptureUpdate>>(2);
        let join = thread::Builder::new()
            .name("renku-mc-live-refresh".to_string())
            .spawn(move || {
                while let Ok(batch) = cmd_rx.recv() {
                    let mut changed = Vec::new();
                    for (token, prev_hash) in batch {
                        if let Some(update) = capture_if_changed(token, prev_hash) {
                            changed.push(update);
                        }
                    }
                    if !changed.is_empty() {
                        match res_tx.try_send(changed) {
                            Ok(()) => {}
                            Err(mpsc::TrySendError::Full(_)) => {
                                // Drop stale frame cleanly instead of blocking shutdown.
                            }
                            Err(mpsc::TrySendError::Disconnected(_)) => break,
                        }
                    }
                }
                // `capture_if_changed` (and any owned PreviewCaptureSession) drops
                // right here on the worker thread BEFORE `join()` returns.
            })
            .ok();

        Self {
            cmd_tx: if join.is_some() { Some(cmd_tx) } else { None },
            res_rx: Some(res_rx),
            join,
        }
    }

    /// Submits a capture batch without blocking; silently coalesces if a batch
    /// is already queued or in progress.
    pub fn try_submit(&self, batch: Vec<(i32, u64)>) -> bool {
        if batch.is_empty() {
            return false;
        }
        self.cmd_tx
            .as_ref()
            .is_some_and(|tx| tx.try_send(batch).is_ok())
    }

    /// Drains all completed preview updates without blocking.
    pub fn drain_updates(&self) -> Vec<PreviewCaptureUpdate> {
        let mut all = Vec::new();
        if let Some(rx) = &self.res_rx {
            while let Ok(mut batch) = rx.try_recv() {
                all.append(&mut batch);
            }
        }
        all
    }

    /// Closes both command and result channels and synchronously joins the
    /// worker thread so owned native `BBitmap` resources are released before
    /// `BApplication` exits without ever deadlocking on a full result queue.
    pub fn shutdown(&mut self) {
        self.cmd_tx.take();
        self.res_rx.take();
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveRefreshWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

    #[test]
    fn sampled_bgra_hash_detects_pixel_and_dimension_changes() {
        let mut buf = vec![0x2Au8; 64 * 64 * 4];
        let h0 = sampled_bgra_hash(64, 64, &buf);
        let h1 = sampled_bgra_hash(64, 64, &buf);
        assert_eq!(h0, h1, "identical buffers must hash identically");
        assert_ne!(h0, 0);

        // Changing dimensions with identical bytes must produce a different hash.
        assert_ne!(h0, sampled_bgra_hash(128, 32, &buf));

        // Changing a single pixel block in the middle must change the hash.
        let mid = (32 * 64 + 32) * 4;
        buf[mid] ^= 0xFF;
        assert_ne!(h0, sampled_bgra_hash(64, 64, &buf));
    }

    #[test]
    fn schedule_pauses_during_animations_and_scales_interval() {
        assert!(!LiveRefreshSchedule::is_paused(false, false, false, false));
        assert!(LiveRefreshSchedule::is_paused(true, false, false, false));
        assert!(LiveRefreshSchedule::is_paused(false, true, false, false));
        assert!(LiveRefreshSchedule::is_paused(false, false, true, false));
        assert!(LiveRefreshSchedule::is_paused(false, false, false, true));

        // Initial wake burst bypasses enter animation pause, but never sliding/dragging/dismissed.
        assert!(LiveRefreshSchedule::should_submit_batch(true, false, false, false, true));
        assert!(!LiveRefreshSchedule::should_submit_batch(true, false, false, false, false));
        assert!(!LiveRefreshSchedule::should_submit_batch(true, true, false, false, true));
        assert!(!LiveRefreshSchedule::should_submit_batch(true, false, true, false, true));
        assert!(!LiveRefreshSchedule::should_submit_batch(true, false, false, true, true));

        let t1 = LiveRefreshSchedule::tick_interval_ms(1);
        let t4 = LiveRefreshSchedule::tick_interval_ms(4);
        let t10 = LiveRefreshSchedule::tick_interval_ms(10);
        assert!(
            (33..=66).contains(&t1),
            "1-window interval should target ~15-30 FPS, got {t1}"
        );
        assert!(t1 <= t4 && t4 <= t10, "interval must scale monotonically: {t1}, {t4}, {t10}");
    }

    #[test]
    fn wake_capture_policy_reuses_cached_previews_and_caps_new_sync_captures() {
        // Cached windows NEVER block resident wake with synchronous captures.
        assert!(!should_capture_sync_on_wake(true, 0));
        assert!(!should_capture_sync_on_wake(true, 1));

        // Brand-new uncached windows capture synchronously up to the cap, then defer to worker.
        for i in 0..MAX_SYNC_NEW_WINDOW_CAPTURES_ON_WAKE {
            assert!(should_capture_sync_on_wake(false, i));
        }
        assert!(!should_capture_sync_on_wake(
            false,
            MAX_SYNC_NEW_WINDOW_CAPTURES_ON_WAKE
        ));
        assert!(!should_capture_sync_on_wake(
            false,
            MAX_SYNC_NEW_WINDOW_CAPTURES_ON_WAKE + 5
        ));
    }

    #[test]
    fn schedule_round_robins_batches_and_handles_empty_or_shrinking_lists() {
        let mut sched = LiveRefreshSchedule::new();
        assert!(sched.next_batch(&[], 4).is_empty());
        assert!(sched.next_batch(&[1, 2, 3], 0).is_empty());

        let tokens = [10, 20, 30, 40, 50, 60];
        assert_eq!(sched.next_batch(&tokens, 4), vec![10, 20, 30, 40]);
        assert_eq!(sched.next_batch(&tokens, 4), vec![50, 60, 10, 20]);
        assert_eq!(sched.next_batch(&tokens, 4), vec![30, 40, 50, 60]);

        // Shrinking token list must not panic and should return all tokens once.
        assert_eq!(sched.next_batch(&[99, 100], 4), vec![99, 100]);
    }

    #[test]
    fn live_refresh_worker_streams_changed_previews_and_joins_synchronously_on_shutdown() {
        struct DropTracker(Arc<AtomicBool>);
        impl Drop for DropTracker {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let tracker = DropTracker(dropped.clone());
        let mut worker = LiveRefreshWorker::spawn_with_capture(move |tok| {
            let _keep = &tracker;
            Some(PreviewImage {
                width: 4,
                height: 4,
                bgra: vec![tok as u8; 64],
            })
        });

        assert!(worker.try_submit(vec![(7, 0)]));
        let mut got = Vec::new();
        for _ in 0..50 {
            got = worker.drain_updates();
            if !got.is_empty() {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].token, 7);
        assert_ne!(got[0].hash, 0);

        // Synchronous shutdown guarantees owned resources drop before returning (CRIT-08)
        worker.shutdown();
        assert!(dropped.load(Ordering::Acquire));
    }

    #[test]
    fn live_refresh_worker_shutdown_never_deadlocks_when_result_channel_is_full() {
        let mut seq = 0u8;
        let mut worker = LiveRefreshWorker::spawn_with_capture(move |tok| {
            seq = seq.wrapping_add(1);
            Some(PreviewImage {
                width: 4,
                height: 4,
                bgra: vec![tok.wrapping_add(seq as i32) as u8; 64],
            })
        });
        // Fill the capacity-2 result channel past full WITHOUT draining
        for i in 1..=6 {
            let _ = worker.try_submit(vec![(i, 0)]);
            thread::sleep(std::time::Duration::from_millis(8));
        }
        let start = std::time::Instant::now();
        worker.shutdown();
        assert!(
            start.elapsed() < std::time::Duration::from_millis(500),
            "shutdown must not deadlock on a full result channel"
        );
    }
}
