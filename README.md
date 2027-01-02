# RenkuMissionControl

[![CI](https://github.com/ltouati/RenkuMissionControl/actions/workflows/ci.yml/badge.svg)](https://github.com/ltouati/RenkuMissionControl/actions/workflows/ci.yml)

A live window overview, visual workspace switcher, and keyboard window snapper for RenkuOS.

![RenkuMissionControl live window overview in Light Mode](docs/screenshots/mission-control-light.png)

| Dark Mode | Quick-Zoom (`Space`) |
| :---: | :---: |
| ![Dark Mode](docs/screenshots/mission-control-dark.png) | ![Quick-Zoom](docs/screenshots/mission-control-quick-zoom.png) |

| French Localization | Fluid Workspace Slide |
| :---: | :---: |
| ![French Localization](docs/screenshots/mission-control-fr.png) | ![Fluid Workspace Slide](docs/screenshots/mission-control-space-slide.png) |

## What it does

- **Live window overview**: Spreads every open window on the current workspace into a clean, non-overlapping grid with native app icons and golden Haiku tabs intact.
- **Space Quick-Zoom**: Press `Space` to smoothly enlarge the selected or hovered window for a closer look without leaving Mission Control.
- **Multi-row workspace bar**: View and manage up to 32 workspaces across custom `Columns × Rows` grids with inline `+` / `×` controls and tooltips, drag-and-drop window transfer, and fluid keyboard or 4-finger trackpad swipes.
- **Keyboard window snapping**: Tile, maximize, or center the active window with `Ctrl+Alt+Arrows` while automatically respecting Deskbar bounds.
- **HiDPI-ready and energy-efficient**: Scales cleanly at large font sizes (18pt HiDPI) with zero text clipping, respects Reduce Motion, and idles at 0 Hz in resident standby.
- **Matches your system**: Automatically follows Light and Dark appearance and includes 5 built-in languages (English, French, German, Spanish, and Japanese).

## Quick Start

Install from RenkuOS packages:

```sh
pkgman install renku_mission_control
```

Register the default global shortcuts (one-time setup):

```sh
renku-mission-control --install-shortcuts
```

- **Open Mission Control**: Press `F3`, `Ctrl+Up`, or swipe up with 4 fingers — or launch **Deskbar → Applications → Mission Control**.

### Keyboard & Trackpad Shortcuts

| Input | Action |
| :--- | :--- |
| `F3` / `Ctrl+Up` / 4-finger swipe up | Open or close Mission Control (global) |
| `Space` | Toggle Quick-Zoom peek on the selected or hovered window |
| `Enter` / Click | Focus the selected window and close Mission Control |
| `Arrow Keys` / `Tab` / `Shift+Tab` | Navigate across open windows |
| `Ctrl+Left` / `Ctrl+Right` (or 4-finger swipe) | Slide to the previous or next workspace (`Ctrl+Up`/`Down` on multi-row grids) |
| `1`–`9` | Jump directly to Workspace 1–9 |
| Drag window → Workspace or `+` | Move a window to another workspace (or create a new one) |
| `Esc` | Exit Quick-Zoom, or close Mission Control |
| `Ctrl+Alt+Left` / `Right` / `Up` / `Down` | Snap active window left, right, maximize, or center (global) |

<details>
<summary><strong>Command-Line Options</strong></summary>

```sh
renku-mission-control                           # Toggle Mission Control overlay
renku-mission-control --daemon                  # Start hidden as a resident background daemon
renku-mission-control --one-shot                # Run once and exit on dismiss
renku-mission-control --quit                    # Quit a running resident instance
renku-mission-control --keep-open               # Keep the overlay open (implies --one-shot)
renku-mission-control --quick-zoom              # Toggle Quick-Zoom peek on the running overlay
renku-mission-control --grid 3x2                # Override workspace grid dimensions (up to 32)
renku-mission-control --workspace 2             # Start on 1-based workspace N
renku-mission-control --switch-workspace right  # Switch workspace (left|right|up|down)
renku-mission-control --snap left               # Snap active window (left|right|top-left|top-right|bottom-left|bottom-right|maximize|center)
renku-mission-control --appearance dark         # Force appearance (light|dark)
renku-mission-control --locale fr               # Override UI locale (en|fr|de|es|ja)
renku-mission-control --reduce-motion           # Disable enter/exit and slide animations
renku-mission-control --force-overlay           # Use screenshot overlay instead of live compositor zoom
renku-mission-control --preview-progress 0.5    # Freeze workspace slide at normalized progress (0..1)
renku-mission-control --install-shortcuts       # Register default RenkuOS keyboard shortcuts
renku-mission-control --help                    # Show usage
```

</details>

<details>
<summary><strong>Building from Source</strong></summary>

```sh
# Host unit tests & lint (Linux)
cargo test --target x86_64-unknown-linux-gnu
cargo clippy --target x86_64-unknown-linux-gnu --all-targets -- -D warnings

# Cross-compile & package .hpkg for RenkuOS x86_64
cargo build -Z build-std=std,panic_unwind --release --target x86_64-unknown-haiku
VERSION=0.1.0 ./scripts/build-hpkg.sh
```

</details>

<details>
<summary><strong>Architecture &amp; Privacy</strong></summary>

- **Safe Rust core (`#![forbid(unsafe_code)]`)**: Layout solver (`src/expose_layout.rs`), keyframe & spring animation timelines (`src/animation.rs`), workspace grid geometry (`src/workspaces.rs`), Deskbar-aware snap math (`src/snap.rs`), and 5-locale `.catkeys` catalog loader (`src/i18n.rs`).
- **Native Haiku bridge**: Thin C++ bridge (`cpp/mission_control_bridge.cpp` + `src/bridge.rs`) querying live window previews (`BPrivate::get_window_preview`), native HVIF icons (`BNodeInfo::GetTrackerIcon`), workspace layout, and zero-flash VSync-locked workspace transitions with display-mode sync.
- **Resident 0 Hz standby & IPC safety**: Keeps a single user-owned instance gated by `0600`/`O_NOFOLLOW` lock files and disarms all animation/refresh timers while hidden. All window previews stay strictly in local memory and are never written to disk.

</details>

## License

MIT — see [LICENSE](LICENSE).
