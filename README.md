# Chess Study for Omarchy

Native Linux chess study workspace designed for [Omarchy](https://omarchy.org/) (Arch + Hyprland + live theme switching).

Built in Rust around a calm 4-hub UI (**Study**, **Games**, **Train**, **Repertoire**) powered by GTK 4 + Libadwaita, bundled SQLite (`study.sqlite` v15/v16 compatible), warm UCI Stockfish sessions, optional local `whisper-cli` voice note transcription, and live `colors.toml` + `SIGUSR1` theme reloading.

See [docs/SPEC.md](docs/SPEC.md) for the full architecture spec, wireframes, and milestone roadmap.

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `crates/chess-core` | Pure-Rust domain rules, cycle-safe PGN, pooled SQLite (`v16`), warm UCI `EngineSession`, Stockfish auto-detect, Chess.com sync with rename aliases, move grading, scouting, Training Gym, Repertoire Insights (Wilson 95% LB + transposition mistake patterns), opening lookup/family grouping, persisted Guess-the-Move & repertoire progress |
| `crates/chess-theme` | Omarchy `colors.toml` parser (flat, `[colors]`, and Alacritty-style nested tables), `light.mode` detection, semantic surface/grade/board derivation, GTK 4 CSS overlay generator, live theme watcher (mtime/symlink polling + Unix `SIGUSR1`) |
| `crates/chess-audio` | Pure-Rust 16 kHz mono WAV reader/writer (32 MiB cap, atomic rename), stereo/sample-rate resampler + RMS peak meter, synthesized muted-wood move/capture taps, typed `AudioRecorder` state machine, cancellable/timeout-guarded `whisper-cli` wrapper |
| `crates/chess-state` | Toolkit-independent UI state machines, XDG paths & atomic `config.toml`, board geometry/interaction (click, drag, roving keyboard focus, arrows, promotion), move-list row builder, eval/Key Moments summary, `Ctrl+K` fuzzy command palette, and isolated warm-UCI background channels |
| `crates/chess-app` | Native GTK 4 + Libadwaita desktop binary (`chess-study`) with top `AdwViewSwitcher`, responsive Hyprland breakpoints (`960px` / `760px`), `Ctrl+K` command palette, `resvg` HiDPI chessboard, vertical eval bar, Cairo eval/trend charts, full **Study** (`Moves` · `Explorer` · `Engine` · `Review`), **Games** (`Games` · `Overview` · `Openings` · `Insights` · `Scout`), **Train** (`Gym` · `Guess the Move` · `History`), and **Repertoire** hubs, live PipeWire/PulseAudio/ALSA audio & voice recording, and `AdwPreferencesDialog` |

*(Audio playback and 16 kHz mono voice capture use native PipeWire `pw-play`/`pw-record`, falling back to PulseAudio `paplay`/`parecord` or ALSA `aplay`/`arecord`, with optional on-device transcription via `whisper-cli`.)*

## Build & Test

Core crates (zero GUI library requirement — works offline on macOS and Linux):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

GTK 4 / Libadwaita desktop app (requires `gtk4` >= 4.14 and `libadwaita` >= 1.5; on Arch/Omarchy `pacman -S gtk4 libadwaita pkgconf`):

```sh
cargo run --release --manifest-path crates/chess-app/Cargo.toml
```

Or build and install the Arch package directly on Omarchy:

```sh
cd packaging/arch && makepkg -si
```

## XDG Paths & Environment

- **Data / DB / audio:** `$CHESS_STUDY_DATA` → `$XDG_DATA_HOME/chess-study/` → `~/.local/share/chess-study/`
- **Config:** `$XDG_CONFIG_HOME/chess-study/config.toml` → `~/.config/chess-study/config.toml`
- **Assets override:** `$CHESS_STUDY_ASSETS` (auto-detects `/usr/share/chess-study` and repo-relative `assets/`)
- **Engine override:** `$CHESS_STUDY_ENGINE` (auto-detects `/usr/bin/stockfish`, `/usr/local/bin/stockfish`, `/opt/homebrew/bin/stockfish`, or `PATH`)
- **Theme override:** `$OMARCHY_THEME_DIR/colors.toml` (auto-detects `~/.local/state/omarchy/current/theme/colors.toml`, with fallback to legacy `~/.config/omarchy/current/theme/colors.toml`)

## Database Compatibility

`chess-core` opens existing `study.sqlite` databases (`v1`–`v15`) and upgrades them inside a single `BEGIN IMMEDIATE` transaction to `v16` (adding `master_sessions`, `repertoire_progress`, and `chesscom_accounts.aliases`). Databases with `user_version > 16` are rejected safely.

## Omarchy Theme Hook (Optional)

Install `packaging/arch/omarchy-theme-set.hook` as a drop-in hook so existing Omarchy hooks are preserved (`install -Dm755 packaging/arch/omarchy-theme-set.hook ~/.config/omarchy/hooks/theme-set.d/chess-study`) to push instant `SIGUSR1` reloads on `Super + Alt + Space` theme switches:

```sh
#!/bin/sh
pkill -USR1 -x chess-study 2>/dev/null || true
```

## Artwork Licenses

Chess piece SVGs (`cburnett`, `merida`, `chessnut`), wood textures, and upstream licenses live in `assets/` with attribution in `assets/licenses/`.
