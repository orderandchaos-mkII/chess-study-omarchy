# Omarchy Machine Handoff Notes

This repository implements **Milestones 1, 2, and 3** of [`docs/SPEC.md`](docs/SPEC.md) and has been built, audited, hardened, and visually verified natively on Arch/Omarchy (GTK 4.24, Libadwaita 1.10, Rust 1.100, Stockfish 19). All 5 crates compile cleanly with `rustfmt` and `clippy --all-targets -- -D warnings`, with zero GTK/GLib/Pango/Adwaita runtime warnings.

---

## 1. Current Status by Milestone

| Milestone | Status | Notes |
| --- | --- | --- |
| **M1** — Repo scaffold, `chess-core` (v16 + Insights + openings), `chess-theme`, `chess-audio` | **Done & verified** | Schema upgrades `v1..v15` → `v16` atomically (`master_sessions`, `repertoire_progress`, `chesscom_accounts.aliases`). |
| **M2** — `chess-state` + GTK 4 / Libadwaita `chess-app` shell + board + `Study` hub | **Done & verified** | Compiled, clippy-clean, tested with Stockfish 19, and visually verified across dark/light Omarchy themes and Hyprland tiling widths (`1280×800`, `860×860`, `560×920`). |
| **M3** — `Games` hub (`Games` / `Overview` / `Openings` / `Insights` / `Scout`) | **Done & verified** | Full `chess_state::games` + `crates/chess-app/src/views/games.rs`: 50-row paged Games table, single-click open in Study (`← Back to Games`, auto-flip when playing Black), `[•••]` menu, batch Stockfish review (up to 10 / 40), 4-KPI Overview + Cairo trend/bar chart + breakdown switcher, family-grouped sortable Openings, Wilson 95% LB Insights + transposition mistake jumps, latest-40 Scout reports, and Chess.com connect/sync/rename-alias manager. |
| **M4** — `Train` hub (`Gym` / `Guess the Move` / `History`), `Repertoire` hub, live `cpal` audio | **Pending** | Placeholder stubs in `stubs.rs`. `chess-audio` exposes `CaptureBackend` trait ready for `cpal` PipeWire/ALSA wiring; `store` already has v16 persistence for `master_sessions` and `repertoire_progress`. |
| **M5** — Arch packaging & Omarchy live verification | **Files ready** | `packaging/arch/{PKGBUILD,dev.orderandchaos.ChessStudy.desktop,omarchy-theme-set.hook,hyprland.conf.example}` + `.github/workflows/ci.yml`. |

### Architectural Choice Note (`gtk4` + `libadwaita` vs `relm4`)

`docs/SPEC.md` originally noted `relm4`, and we intentionally used **direct `gtk4 = "0.9"` (`v4_14`) + `libadwaita = "0.7"` (`v1_5`)** paired with a clean toolkit-independent Elm-style state crate (`crates/chess-state`) and typed `StudyAction` / `AppEvent` message loop. This avoids proc-macro drift, keeps build times fast, targets both Ubuntu 24.04 CI and Arch/Omarchy, and allows testing every UI state transition without GTK headers.

### Why `crates/chess-app` Is Currently Excluded from Root `Cargo.toml`

Root `Cargo.toml` sets `exclude = ["crates/chess-app"]` and `crates/chess-app/Cargo.toml` has an empty `[workspace]` table so offline macOS runs could resolve `Cargo.lock` without GTK crates cached. Once building on Omarchy with network access, you can either keep the split or merge `crates/chess-app` into the root workspace with a single unified `Cargo.lock` (updating `.github/workflows/ci.yml` and `packaging/arch/PKGBUILD` `--locked` accordingly).

---

## 2. First-Run Commands on Omarchy

### Install Arch dependencies

```sh
sudo pacman -S --needed gtk4 libadwaita pkgconf curl
# Stockfish is not in official Arch repos — install from AUR or upstream GitHub release
# (official-stockfish/Stockfish) into ~/.local/bin/stockfish or /usr/local/bin/stockfish.
# Optional on-device voice note transcription (whisper-cli):
# yay -S whisper.cpp   # or your preferred AUR helper
```

Ensure Rust stable supports **edition 2024** (`rustc --version` ≥ 1.88; recommended latest stable via `rustup update stable`).

### Verify core crates

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

*(Optional real-Stockfish integration tests — 8 `#[ignore]`d tests):*

```sh
CHESS_STUDY_TEST_ENGINE="$HOME/.local/bin/stockfish" cargo test --workspace -- --ignored engine gym native_review
```

### First Linux compile & launch of `chess-study`

```sh
cargo clippy --manifest-path crates/chess-app/Cargo.toml --all-targets -- -D warnings
cargo run --release --manifest-path crates/chess-app/Cargo.toml
```

*(Tip: generate and commit `crates/chess-app/Cargo.lock` once it builds cleanly, or fold `crates/chess-app` into the root workspace.)*

### Optional: Install Arch package locally (adds Walker `.desktop` entry & icon)

```sh
cd packaging/arch && makepkg -si
```

### Optional: Install instant Omarchy theme-switch hook (`SIGUSR1`)

```sh
install -Dm755 packaging/arch/omarchy-theme-set.hook \
  ~/.config/omarchy/hooks/theme-set.d/chess-study
```

*(Even without the hook, `chess-theme` polls `~/.local/state/omarchy/current/theme/colors.toml` — falling back to legacy `~/.config/omarchy/current/theme/` — inode/generation swaps, `mode = "light"`, and sibling `light.mode` every 250 ms.)*

---

## 3. Pointing at Your Existing `study.sqlite` (Optional)

The original 16 GiB database (`v15`) is backward-compatible and upgrades atomically to `v16` in a single `BEGIN IMMEDIATE` transaction on startup (make a quick backup first if testing with production data):

```sh
CHESS_STUDY_DATA=/path/to/dir-containing-study-sqlite \
  cargo run --release --manifest-path crates/chess-app/Cargo.toml
```

Default paths when unset:
- **Data / DB / audio:** `~/.local/share/chess-study/`
- **Config:** `~/.config/chess-study/config.toml`
- **Assets:** auto-discovered from `$CHESS_STUDY_ASSETS`, `/usr/share/chess-study`, or repo-relative `assets/`

---

## 4. Likely Minor Tweaks on First Linux Compile

`crates/chess-app` hasn't hit `rustc` with Linux GTK headers yet. If `cargo clippy` flags anything, the most likely spots are:

1. **`adw::BreakpointCondition::new_length`:** Check argument order `(MaxWidth, 960.0, LengthUnit::Px)` against the resolved `libadwaita 0.7` patch version in `crates/chess-app/src/app.rs`.
2. **`adw::PreferencesDialog::builder()` / `adw::Dialog::builder()`:** Requires `libadwaita` feature `v1_5` (already enabled in `crates/chess-app/Cargo.toml`).
3. **`gtk::DropTarget::new(gio::File::static_type(), ...)`:** In `app.rs`, verify whether multi-file drops from your file manager send `gdk::FileList` vs `gio::File` (adding `gdk::FileList` support is ~6 lines if your file manager sends a list on Wayland).
4. **Clippy pedantic/new lints** on newer `rustc`: fix and keep `-D warnings` green.

---

## 5. Smoke-Test Checklist on Omarchy

- [ ] **Live theme switching:** Press `Super + Alt + Space` — header, surfaces, move grades, eval bar, and `Omarchy` flat board preset update smoothly without restart; light themes flip `AdwStyleManager` automatically (`light.mode` or luminance).
- [ ] **Hyprland narrow tiling:** Tile to ~50% width (`760–959px` → compact `Narrow` switcher) and vertical/33% split (`< 760px` → board stacks cleanly on top, tool pane below, zero overflow).
- [ ] **Piece drag-and-drop & click-to-move:**
  - Hovering movable piece shows `grab` cursor; dragging switches to `grabbing`.
  - Soft ghost piece (`0.26` alpha) stays on origin square; dragged piece lifts (`1.12×`) under cursor.
  - Hovering a legal target highlights the square with an accent ring.
  - Illegal / off-board drop snaps back cleanly; releasing mid-drag on cancel/interrupt doesn't stick.
  - Sub-4px click selects/deselects normally; dragging or clicking a pawn onto rank 8/1 pops up the promotion chooser.
- [ ] **PGN file drag-and-drop:** Drag a `.pgn` file onto the window to trigger background import with the dismissible top progress banner + `Stop` button.
- [ ] **Right-click annotations:** Right-click toggles square highlight; right-drag draws arrow (`Shift` = secondary green arrow); left-click clears.
- [ ] **Keyboard controls:** `Ctrl+K` command palette, `Ctrl+1..4` hubs, `Ctrl+,` preferences, `?` shortcuts, `←/→` or `h/l` step moves, `↑/↓` cycle variation or jump start/end, `f` flip, `e` toggle live Stockfish, `Tab` → arrows → `Space` roving board cursor, `Escape` dismisses one layer per press.
- [ ] **Study tabs:** `Moves` (opening detection, comment input, variations), `Explorer` (DB dropdown, `Position` vs `Opening ECO`, inline W/D/L bars, click game to load), `Engine` (MultiPV 1/2/3, warm session, `+` append PV, `Play from here` with Elo cap), `Review` (run review → clickable Cairo eval graph + top 5 Key Moments jumping to pre-move ply + collapsed `Details`).

---

## 6. Next Session Roadmap (Milestones 3 & 4)

1. **First:** Get `cargo clippy --manifest-path crates/chess-app/Cargo.toml --all-targets -- -D warnings` and `cargo run --release` green on Omarchy, run through the checklist above, and commit any fixes + lockfile.
2. **Milestone 3 — `Games` hub (`crates/chess-app/src/views/games.rs`):**
   - Virtualized `gtk::ColumnView` / `ListView` game list, 1-line filter bar + `Filters ▾` popover with removable chips, single-click opens directly in `Study` (`Review` if analyzed, else `Moves`), `[•••]` row menu, batch review (up to 10).
   - `Overview` (4 KPI cards + 1 toggleable Cairo chart: Rating / Accuracy / Activity + single breakdown switcher below).
   - `Openings` (White/Black grouped via `chess_core::openings::family`, sortable, W/D/L bars, min-games spinner).
   - `Insights` (wired to `chess_core::insights::compute` & `unreviewed_ids` — Wilson 95% LB verdict pills, `?` threshold popover, transposition mistake cards jumping straight to `Study → Review` at pre-move ply).
   - `Scout` (saved latest-40 snapshot selector + `New scout report`, concise strength/leak lead cards, collapsed detail tables).
   - Public Chess.com profile connect/sync/disconnect + rename alias editor in Preferences / Games header.
3. **Milestone 4 — `Train` & `Repertoire` hubs + live `cpal` audio:**
   - `Gym` (2-card home: Tactics & Blunder Avoidance; active focus mode hiding eval bar until answered; discovery banner; unscored replays; `← Back to Gym` pill in `Study` with hidden exercise moves stripped).
   - `Guess the Move` (resumes persisted `master_sessions` across restarts; inline `cpal` PipeWire/ALSA recorder wired into `chess_audio::CaptureBackend` with 20 Hz RMS level meter; optional `whisper-cli` transcript chip; `History` tab with WAV playback & annotated PGN export).
   - Move placement sound playback using `chess_audio::{synthesize_move_tap, synthesize_capture_tap}` over `cpal` output stream.
   - `Repertoire` two-pane master-detail (White/Black grouped chapters, mastery bars, edit/import PGN, cross-run line drilling persisted via `store::record_repertoire_attempt` / `store::chapter_progress`).

---

## 7. Quick Git Reminder

- Repo: `orderandchaos-mkII/chess-study-omarchy`
- Mac SSH remote alias used: `git@github.com-orderandchaos-mkII:orderandchaos-mkII/chess-study-omarchy.git`
- Local git signing key on Mac was switched to `id_ed25519_github_orderandchaos_mkII.pub` after root commit `08f3895`; update `user.email` locally if you prefer your `orderandchaos-mkII` noreply email on future commits.
