# Chess Study for Omarchy

Native Linux chess study workspace designed for [Omarchy](https://omarchy.org/) (Arch + Hyprland + live theme switching).

Built in Rust around a calm 4-hub UI (**Study**, **Games**, **Train**, **Repertoire**) powered by GTK 4 + Libadwaita, bundled SQLite (`study.sqlite` v15/v16 compatible), warm UCI Stockfish sessions, optional local `whisper-cli` voice note transcription, and live `colors.toml` + `SIGUSR1` theme reloading.

See [docs/SPEC.md](docs/SPEC.md) for the full architecture spec, wireframes, and milestone roadmap.

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `crates/chess-core` | Pure-Rust domain rules, cycle-safe PGN, pooled SQLite (`v16`), warm UCI `EngineSession`, Stockfish auto-detect, Chess.com sync with rename aliases, move grading, scouting, Training Gym, Repertoire Insights (Wilson 95% LB + transposition mistake patterns), opening lookup/family grouping, persisted Guess-the-Move & repertoire progress |
| `crates/chess-theme` | Omarchy `colors.toml` parser (flat & `[colors]` table formats), `light.mode` detection, semantic surface/grade/board derivation, GTK 4 CSS overlay generator, live theme watcher (mtime/symlink polling + Unix `SIGUSR1`) |
| `crates/chess-audio` | Pure-Rust 16 kHz mono WAV reader/writer (32 MiB cap, atomic rename), stereo/sample-rate resampler + RMS peak meter, synthesized muted-wood move tap, typed `AudioRecorder` state machine, optional `cpal` live capture feature, cancellable/timeout-guarded `whisper-cli` wrapper |

*(Milestone 2 adds `crates/chess-app`: the Relm4 + GTK 4 + Libadwaita desktop binary `chess-study`.)*

## Build & Test

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

On macOS/offline environments reusing an existing Cargo cache, pass `--offline` and set `CARGO_HOME`.

## XDG Paths & Environment

- **Data / DB / audio:** `$CHESS_STUDY_DATA` → `$XDG_DATA_HOME/chess-study/` → `~/.local/share/chess-study/`
- **Config:** `$XDG_CONFIG_HOME/chess-study/config.toml` → `~/.config/chess-study/config.toml`
- **Engine override:** `$CHESS_STUDY_ENGINE` (auto-detects `/usr/bin/stockfish`, `/usr/local/bin/stockfish`, `/opt/homebrew/bin/stockfish`, or `PATH`)
- **Theme override:** `$OMARCHY_THEME_DIR/colors.toml` (auto-detects `~/.config/omarchy/current/theme/colors.toml` and `~/.local/state/omarchy/current/theme/colors.toml`)

## Database Compatibility

`chess-core` opens existing `study.sqlite` databases (`v1`–`v15`) and upgrades them inside a single `BEGIN IMMEDIATE` transaction to `v16` (adding `master_sessions`, `repertoire_progress`, and `chesscom_accounts.aliases`). Databases with `user_version > 16` are rejected safely.

## Omarchy Theme Hook (Optional)

Drop `packaging/arch/omarchy-theme-set.hook` into `~/.config/omarchy/hooks/theme-set` (`chmod +x`) to push instant `SIGUSR1` reloads on `Super + Alt + Space` theme switches:

```sh
#!/bin/sh
pkill -USR1 -x chess-study 2>/dev/null || true
```

## Arch Packaging

Packaging metadata lives in `packaging/arch/` (`PKGBUILD`, `.desktop` entry for Walker, optional `theme-set` hook, and Hyprland windowrule snippet).

## Artwork Licenses

Chess piece SVGs (`cburnett`, `merida`, `chessnut`) and wood textures live in `assets/` with attribution and full license texts in `assets/licenses/`.
