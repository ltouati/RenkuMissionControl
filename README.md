# RenkuMissionControl

Live **Mission Control / Exposé** window overview, interactive **16:9 workspace switcher**, and **keyboard window snapping** for **RenkuOS** — rendered natively with Rust + **GPUI (`gpui.rs`)** and hardware-accelerated **Virtio-GPU Venus** zero-copy presentation (`AS_SET_3D_OVERLAY`).

---

## Screenshots

| Light Mode (Exposé + Translucent Bar) | Multi-Row Workspace Grid (`3×2`) |
| :---: | :---: |
| ![Mission Control Light Mode](docs/screenshots/mission-control-light.png) | ![Mission Control 3x2 Grid](docs/screenshots/mission-control-grid-3x2.png) |

| Dark Mode (`4×3` Grid) | French Localization (`fr_FR`) |
| :---: | :---: |
| ![Mission Control Dark 4x3](docs/screenshots/mission-control-dark.png) | ![Mission Control French](docs/screenshots/mission-control-fr.png) |

| Fluid macOS-Style Workspace Slide (`Ctrl+Left` / `Ctrl+Right` & Trackpad Swipe) |
| :---: |
| ![Mission Control Fluid Workspace Slide](docs/screenshots/mission-control-space-slide.png) |

---

## What It Does

- **Live Exposé Window Overview**: Scales every open window on the current workspace into a non-overlapping, aspect-ratio-preserving grid using `BPrivate::get_window_preview` (keeping Haiku's golden window tabs and chrome intact) with native HVIF app icons inside beveled title pills.
- **60/120Hz Physics & Keyframe Animations**: Smooth enter/exit window morphs (`keyframe` `EaseOutQuint` / `EaseInOutCubic` + staggered title-pill reveal) paired with GPUI's native analytical `SpringAnimation` for velocity-preserving hover and keyboard-selection lift, with full `--reduce-motion` support and **0.0% idle CPU**.
- **Arbitrary `Columns × Rows` Semi-Transparent Workspace Grid (up to 32 Spaces)**: Translucent macOS-style frosted top bar rendering RenkuOS's true 2D `columns × rows` workspace layout (`BPrivate::get_workspaces_layout` / `set_workspaces_layout`) with live miniature window silhouettes, inline frosted `Columns −/+` and `Rows −/+` steppers, quick `+` column button, hover `×` remove on single-row empty spaces, and **drag-and-drop window transfer onto any `(col, row)` workspace cell or `+`**.
- **Fluid macOS-Style Workspace Transitions (`Ctrl+Left` / `Ctrl+Right` & Trackpad Swipe)**:
  - Smooth horizontal/vertical `EaseOutQuint` space glide (`280 ms`, VSync-locked 60 FPS native 1:1 `BWindow` + `BBitmap` composer with off-screen pre-paint for zero black-frame flash) across a `28 px` dark `#0B1018` gutter with a floating frosted `Workspace N` + dots indicator pill and elastic rubber-band bounce (`200 ms`) at the first/last workspace boundaries.
  - Automatically syncs target workspace display mode (`BScreen::SetMode`) before activating to eliminate hardware modeset flashes, hides both old and new Deskbar during sliding (restoring Deskbar seamlessly afterward with a failsafe watchdog), and works both inside Mission Control Exposé and directly from the live desktop (`--switch-workspace left|right|up|down`).
- **Global Triggers & Keyboard Window Snapping**:
  - `F3` or `Ctrl+Up` (or macOS-style **4-finger swipe up**) toggles Mission Control.
  - `Ctrl+Left` / `Ctrl+Right` (or **4-finger trackpad swipe left/right**) glides smoothly between workspaces (traversing all spaces linearly across rows even on Haiku's default `2×2` grid).
  - `Ctrl+Alt+Left` / `Right` / `Up` / `Down` snaps the active window to left half, right half, maximize, or centered Deskbar-aware bounds.
  - Dragging any resizable window to a screen edge or corner triggers `app_server`'s magnetic snap preview and restores pre-snap size on drag-out ([RenkuOS/Source#2234](https://github.com/RenkuOS/Source/pull/2234)).
- **Localized & Theme-Aware**: Automatically follows RenkuOS Light / Dark appearance and ships `.catkeys` catalogs for **English, French, German, Spanish, and Japanese**.

---

## Quick Start on RenkuOS

### 1. Install the `.hpkg`

Copy `renku_mission_control-0.1.0-1-x86_64.hpkg` to `/boot/system/packages/` (or `/boot/home/config/packages/`).

### 2. Register Global Shortcuts

```sh
renku-mission-control --install-shortcuts
```

This idempotently registers `F3`, `Ctrl+Up`, `Ctrl+Left`, `Ctrl+Right`, and `Ctrl+Alt+Left/Right/Up/Down` in `/boot/home/config/settings/shortcuts_settings`.

### 3. Keyboard & Trackpad Controls Inside Mission Control

| Input | Action |
| :--- | :--- |
| `F3` / `Ctrl+Up` / `Esc` | Toggle or close Mission Control |
| `Ctrl+Left` / `Ctrl+Right` | Fluidly slide to the previous / next workspace (rubber-band bounce at edges) |
| Two-finger horizontal scroll / 4-finger swipe | Fluidly glide between workspaces inside Exposé |
| `Arrow Keys` / `Tab` | Move selection across the 2D window grid |
| `Enter` / `Space` / Click | Focus selected window (unminimizes automatically) |
| `1` – `9` | Jump directly to Workspace 1–9 with fluid slide |
| Drag window → Workspace / `+` | Move window to an existing or brand-new workspace |

### CLI Options

```sh
renku-mission-control                           # Toggle Mission Control overlay
renku-mission-control --install-shortcuts       # Register F3, Ctrl+Up, Ctrl+Left/Right, and Ctrl+Alt+Arrows
renku-mission-control --switch-workspace right  # Fluid space slide (left|right|up|down) or bounce at edge
renku-mission-control --snap left               # Snap active window (left|right|top-left|top-right|bottom-left|bottom-right|maximize|center)
renku-mission-control --appearance dark         # Preview in Dark Mode (light|dark)
renku-mission-control --locale fr               # Preview in a specific locale (en|fr|de|es|ja)
renku-mission-control --grid 3x2                # Preview an arbitrary columns×rows workspace grid (up to 32)
renku-mission-control --reduce-motion           # Disable enter/exit and slide animations
```

---

## Developer Guide

### Architecture

- `src/expose_layout.rs` (`#![forbid(unsafe_code)]`): Optimal row-partitioning non-overlapping Exposé layout solver preserving aspect ratios and desktop centroids, plus 2D spatial keyboard navigation.
- `src/animation.rs` (`#![forbid(unsafe_code)]`): `keyframe`-powered `MissionTimeline` (`EaseOutQuint` enter morph, `EaseInOutCubic` exit reverse, staggered `keyframes!` title-pill reveal, `CanTween` for `Rect`, `reduce_motion` support).
- `src/workspaces.rs` (`#![forbid(unsafe_code)]`): 16:9 workspace strip geometry, miniature window mapping, `+`/remove rules, and drop-target hit testing.
- `src/snap.rs` (`#![forbid(unsafe_code)]`): Deskbar-aware work-area calculation and snap-rect solver mirroring `app_server`'s `SnapZoneSolver`.
- `src/shortcuts.rs` / `src/i18n.rs` / `src/icons.rs` / `src/instance.rs`: Atomic `shortcuts_settings` specs, 5-locale `.catkeys` loader, 4×4 supersampled AA icons, and `0600`/`O_NOFOLLOW` single-instance toggle.
- `cpp/mission_control_bridge.cpp` + `src/bridge.rs`: Zero-fork native Haiku bridge calling `BPrivate::get_window_order`, `get_window_info`, `BPrivate::get_window_preview`, `BPrivate::keep_window_previews`, `BNodeInfo::GetTrackerIcon`, and runtime-`dlsym`-resolved `BPrivate::set_window_workspaces` / `BPrivate::snap_window` (compatible with both PR #2234 and older `libbe.so` builds).
- `src/bin/renku-mission-control.rs`: Fullscreen borderless GPUI `WindowKind::PopUp` combining `keyframe` timelines with GPUI's native `SpringAnimation` hover/focus physics.

### Host Tests & Linting (Linux)

```bash
cargo test --target x86_64-unknown-linux-gnu
cargo clippy --target x86_64-unknown-linux-gnu --all-targets -- -D warnings
```

### Cross-Compile & Package for RenkuOS (`x86_64-unknown-haiku`)

```bash
cargo build -Z build-std=std,panic_unwind --release --target x86_64-unknown-haiku
./scripts/build-hpkg.sh
```

### License

MIT — see [LICENSE](LICENSE).
