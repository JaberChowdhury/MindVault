# MindVault

[![CI](https://github.com/JaberChowdhury/MindVault/actions/workflows/ci.yml/badge.svg)](https://github.com/JaberChowdhury/MindVault/actions/workflows/ci.yml)
[![Dependency audit](https://github.com/JaberChowdhury/MindVault/actions/workflows/audit.yml/badge.svg)](https://github.com/JaberChowdhury/MindVault/actions/workflows/audit.yml)

**MindVault** is a standalone, Obsidian-style markdown vault app written in Rust with a GPU-rendered UI (GPUI/Bezel).

It is an experimental Rust-flavored notes workspace: file explorer, tabs, live markdown editing/preview, outline/backlinks panels, DBDelve-inspired theme support (including glass themes), and an in-app settings UI.

> Status: early prototype. You can open an existing folder as a vault (reads `.md` files). Editing is in-memory; `Ctrl/Cmd+S` saves the active note to disk when it came from a file.

## Install

Prebuilt releases (Linux x86_64, macOS arm64, Windows x86_64) are published on
[GitHub Releases](https://github.com/JaberChowdhury/MindVault/releases). The
installers download the latest release, verify it against the release's
`SHA256SUMS`, and set up the app entry/icon for your platform:

Linux / macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.ps1 | iex
```

Pin a version with `MINDVAULT_VERSION=v0.2.0`, or preview what the installer
would do with `MINDVAULT_DRY_RUN=1`. Linux installs to `~/.local/lib/mindvault`
(symlinks in `~/.local/bin`, desktop entry + icon in `~/.local/share`), macOS
to `~/Applications/MindVault.app`, and Windows to
`%LOCALAPPDATA%\Programs\MindVault` with a Start Menu shortcut.

## Features

- **Obsidian-like workspace shell**: ribbon, left sidebar (files/search/bookmarks), tabbed editor, right inspector (outline/backlinks), status bar.
- **Vault explorer**: open an existing Markdown vault/folder from your system, browse folders/notes with icons, and use row context menus (open, reveal, copy path, close tab).
- **Markdown editor**: live preview/source mode with the Bezel editor/markdown stack.
- **GPU-rendered desktop UI**: built on `bezel-gpui` / `gpui_platform`.
- **Theme system**: bundled dark/light themes, including DBDelve-inspired glass variants.
- **In-app settings**: Obsidian-style settings modal (Appearance/themes, editor/view options, hotkeys/about).
- **Client-decorated window**: app-drawn titlebar and window controls (minimize/maximize/close).
- **Keyboard-first workflow**: common note/navigation chords (`Cmd` on macOS, `Ctrl` on Linux/Windows).

## Screenshot / Shot

You can render a headless frame (no compositor required):

```sh
cargo run -p markdown-editor --example shot -- /tmp/mindvault.png
SHOT_APPEARANCE=dark cargo run -p markdown-editor --example shot -- /tmp/mindvault-dark.png
```

## Run

```sh
cargo run -p markdown-editor
```

## Build

```sh
cargo build -p markdown-editor
```

## Keyboard Shortcuts

| Chord | Action |
| --- | --- |
| `Ctrl+Shift+N` | New note |
| `Ctrl+W` | Close current tab |
| `Ctrl+O` | Quick switcher (find or create a note; `#` jumps to a heading) |
| `Ctrl+S` | Save editor content back to the in-memory vault |
| `Ctrl+Shift+E` | Toggle Live preview / Source |
| `Ctrl+Shift+B` | Toggle left sidebar |
| `Ctrl+Shift+R` | Toggle right sidebar |
| `Ctrl+,` | Open settings |
| `Esc` | Close settings |
| `Ctrl+B` / `Ctrl+I` / `Ctrl+E` | Bold / italic / inline code (editor) |

`Cmd` replaces `Ctrl` on macOS.

## Project Layout

```text
.
├── app/                  # MindVault desktop app shell (window, app state, settings, themes)
│   ├── src/app.rs        # Main app shell/state
│   ├── src/main.rs       # Window/bootstrap
│   ├── src/settings.rs   # Settings UI
│   └── src/themes.rs     # Theme definitions (including glass variants)
├── crates/
│   ├── editor/           # Markdown editor component
│   ├── markdown/         # Markdown parsing/rendering
│   ├── ui/               # Shared UI widgets
│   ├── theme/            # Theme primitives
│   ├── motion/           # Animation helpers
│   └── icons/            # Icon set
└── Cargo.toml            # Workspace
```

## Notes

- The current vault content is sample/in-memory data.
- Glass/vibrancy appearance depends on platform/compositor support.
- On Linux, this project enables both Wayland and X11 GPUI platform backends (`gpui_platform` features).

## Linux backend note

`app/Cargo.toml` enables both Linux backends so the app opens a window on Wayland/X11 setups:

```toml
gpui_platform = { workspace = true, features = ["wayland", "x11"] }
```

## CI & dependencies

GitHub Actions (`.github/workflows/ci.yml`) builds and tests the workspace on
Linux, macOS, and Windows, and gates on `cargo fmt --check` and
`./script/clippy` (`-D warnings`). `cargo audit` runs in
`.github/workflows/audit.yml` (weekly and on dependency changes), and
Dependabot proposes weekly Cargo/Actions updates. The Bezel framework is
vendored under `crates/`; how it is pinned and synced from upstream is
documented in [`context/bezel-sync-process.md`](context/bezel-sync-process.md).

## License

MIT (see workspace/crate metadata). If you publish this repository publicly, add a top-level `LICENSE` file that matches your intended licensing.
