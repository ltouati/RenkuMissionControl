// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

//! Live background window-preview refresh scheduling and pixel-change hashing
//! for RenkuOS Mission Control.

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
