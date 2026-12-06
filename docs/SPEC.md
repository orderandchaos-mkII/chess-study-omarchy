# Chess Study for Omarchy — Architecture & UI Design Spec

**Target repo:** `~/code/omarchy/chess-app` (`/Users/orderandchaos/code/omarchy/chess-app`)  
**Stack:** Rust (edition 2024) · **GTK 4 + Libadwaita** (`relm4` / `gtk4-rs` / `libadwaita`) · Bundled SQLite (`rusqlite`) · `resvg` SVG board rendering · `cpal` audio capture (PipeWire/ALSA) · optional local `whisper-cli` · Arch `PKGBUILD`  
**App ID (Wayland `app_id`):** `dev.orderandchaos.ChessStudy`

> [!NOTE]
> **Database compatibility:** The new repo keeps compatibility with your existing SQLite schema (`study.sqlite` v15+), so you can copy or point `CHESS_STUDY_DATA` at your existing 16 GiB database on Omarchy without re-importing games.

---

## 1. Design Principles (Fixing Current UI Overwhelm)

1. **4 calm hubs instead of 9 competing sidebar views** — merge overlapping board views (`Explore`, `Analysis`, `Game review`, `Game library`) into one board workspace with right-pane tabs.
2. **Board-first & tiling-first** — drop marketing titles, breadcrumbs, subtitles, and footers. Support narrow Hyprland splits (`33%` / `50%` tile widths) cleanly with zero `1080×760` minimum lock.
3. **Progressive disclosure over data walls** — show 4 headline metrics and 1 primary chart at a time; move deep breakdowns into focused tabs and move methodology disclaimers into `?` popovers.
4. **One action per surface, power tools via `Ctrl+K`** — replace multi-row toolbars and 4-button game rows with single-click navigation, subtle badges, overflow menus, and a keyboard command palette.
5. **Explicit typed state machines** — replace the old 50+ mutable JS globals and untyped string statuses with Relm4 component state enums, monotonic request generation IDs, and DB-persisted training sessions.
6. **Native Omarchy citizen** — inherit `~/.config/gtk-4.0/gtk.css` automatically for all standard widgets, *and* live-watch `~/.config/omarchy/current/theme/colors.toml` (+ `SIGUSR1`) for the chessboard, eval bar, charts, and move-grade accents.

---

## 2. Repository & Crate Architecture

```text
~/code/omarchy/chess-app/
├── Cargo.toml                  # Workspace root (edition 2024, single Cargo.lock)
├── Cargo.lock
├── README.md
├── .gitignore
├── assets/
│   ├── pieces/                 # 36 SVGs: cburnett, merida, chessnut (copied)
│   ├── textures/               # wood-oak.jpg, wood-table.jpg (copied)
│   ├── licenses/               # Apache-2.0, GPL-2.0, artwork-credits.txt
│   └── icons/                  # dev.orderandchaos.ChessStudy.svg
├── crates/
│   ├── chess-core/             # Pure Rust domain + SQLite + UCI + Chess.com + Insights
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── chess.rs        # shakmaty / pgn-reader legality, cycle-safe PGN
│   │       ├── store/          # Pooled SQLite, v15+ migrations, search, FTS/indexes
│   │       ├── engine.rs       # Warm EngineSession + auto-detect /usr/bin/stockfish
│   │       ├── chesscom.rs     # Public API sync (exclusive 0700 temp dir) + stats
│   │       ├── pgn_import.rs   # Resumable PGN DB import with batch commits
│   │       ├── game_phase.rs   # Position-based opening/middlegame/endgame boundaries
│   │       ├── move_classification/  # Win%, grades, brilliance sacrifice proofs
│   │       ├── personal_analysis.rs  # Warm-session game review + automatic draws
│   │       ├── analytics.rs    # Compact & detailed review metrics + clock parser
│   │       ├── insights.rs     # Ported from archive: Wilson 95% LB + mistake patterns
│   │       ├── scouting.rs     # Latest-40 saved snapshots (single-conn atomic tx)
│   │       ├── tactics.rs      # Motif detection (fork, pin, skewer, mate-in-1, etc.)
│   │       ├── gym/            # Blunder avoidance, full-line tactics, discovery, replays
│   │       ├── repertoire.rs   # Chapters, lines, cross-run persisted progress
│   │       ├── training.rs     # Guess-the-Move FSM (persisted to SQLite!)
│   │       ├── review.rs       # Annotated PGN export with transcripts
│   │       └── time_control.rs # Clock/event/category classification
│   ├── chess-audio/            # Linux/cross-platform audio & optional Whisper
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── capture.rs      # cpal (PipeWire/ALSA) -> 16 kHz mono WAV stream
│   │       ├── playback.rs     # Simple WAV playback (or rodio) with pause/seek
│   │       ├── sound.rs        # Soft synthesized piece-placement tap (zero files)
│   │       └── whisper.rs      # Optional whisper-cli subprocess (timeout + cancel)
│   ├── chess-theme/            # Omarchy colors.toml loader + live watcher
│   │   └── src/
│   │       ├── lib.rs          # OmarchyPalette, light.mode, semantic color derivation
│   │       ├── css.rs          # Generates GTK4 custom CSS overlay string
│   │       └── watch.rs        # notify watcher + SIGUSR1 channel
│   └── chess-app/              # Relm4 + GTK 4 + Libadwaita binary (`chess-study`)
│       └── src/
│           ├── main.rs         # XDG paths, AdwApplication, icon/theme bootstrap
│           ├── app.rs          # Root window, 4-hub split view, Ctrl+K palette, toasts
│           ├── config.rs       # ~/.config/chess-study/config.toml (board, sound, paths)
│           ├── widgets/
│           │   ├── board.rs    # Custom DrawingArea/Snapshot board (drag, click, keys)
│           │   ├── eval_bar.rs # Smooth animated vertical meter (-6..+6 + mate)
│           │   ├── charts.rs   # Cairo eval graph, rating/accuracy lines, W/D/L bars
│           │   ├── moves.rs    # Clickable variation-aware move list
│           │   └── palette.rs  # Ctrl+K command palette AdwDialog
│           └── views/
│               ├── study.rs    # Hub 1: Board + Moves / Explorer / Engine / Review tabs
│               ├── games.rs    # Hub 2: Games / Overview / Openings / Insights / Scout
│               ├── train.rs    # Hub 3: Gym / Guess the Move / History
│               ├── repertoire.rs # Hub 4: Chapters + line drill focus mode
│               └── settings.rs # AdwPreferencesDialog (Engine, Audio, Accounts, Board)
└── packaging/
    └── arch/
        ├── PKGBUILD
        ├── dev.orderandchaos.ChessStudy.desktop
        ├── omarchy-theme-set.hook   # Optional 2-line hook snippet
        └── hyprland.conf.example    # Optional windowrule snippet
```

```mermaid
flowchart TB
    UI["chess-app (Relm4 · GTK 4 · Libadwaita)"]
    Theme["chess-theme (colors.toml + notify + SIGUSR1)"]
    Audio["chess-audio (cpal WAV + whisper-cli)"]
    Core["chess-core (SQLite + UCI EngineSession + Chess.com + Gym + Insights)"]
    Omarchy["~/.config/omarchy/current/theme/"]
    GTKCSS["~/.config/gtk-4.0/gtk.css"]
    DB["~/.local/share/chess-study/study.sqlite"]
    SF["/usr/bin/stockfish (warm UCI)"]
    WH["whisper-cli (optional)"]

    GTKCSS -->|"inherited natively"| UI
    Omarchy -->|"live watch / reload"| Theme
    Theme -->|"OmarchyPalette + CSS"| UI
    UI -->|"typed commands / tokio workers"| Core
    UI -->|"record / play / transcribe"| Audio
    Core --> DB
    Core --> SF
    Audio --> WH
```

### Core Crate Dependencies (Lean, No WebView/Node/Python Runtime)

| Layer | Crates | Arch system packages |
| --- | --- | --- |
| Core (`chess-core`) | `pgn-reader`, `rusqlite` (`bundled`, `hooks`), `serde`, `serde_json`, `sha2`, `chrono` | `curl` (already in Omarchy) |
| Audio (`chess-audio`) | `cpal`, `hound` (16 kHz mono WAV) *(+ `rodio` or `cpal` output for playback/tap)* | `pipewire-alsa` / `alsa-lib`, opt `whisper.cpp` |
| Theme (`chess-theme`) | `toml`, `notify`, `signal-hook` (Unix `SIGUSR1`) | — |
| UI (`chess-app`) | `relm4` (with `libadwaita`), `gtk4`, `libadwaita`, `resvg` (piece SVG → HiDPI `MemoryTexture`), `image` (JPEG wood grain, `jpeg` feature only), `tokio` (`rt-multi-thread`, `sync`), `dirs` | `gtk4`, `libadwaita` |

---

## 3. Copy vs. Leave-Behind Matrix

| Status | Source (`~/code/chess-app`) | Destination / Notes |
| --- | --- | --- |
| **Copy & clean** | `native/src/*.rs` + `gym/` + `move_classification/` | `crates/chess-core/src/`. Strip hardcoded `imports/Database2022/checkpoint.json` hooks & unify duplicated `clock()` parser + `value(role)` helper. |
| **Copy** | `native/tests/{chesscom,database,domain,engine,large_library}.rs` | `crates/chess-core/tests/` |
| **Copy** | `native/ui/appearance/assets/` + `licenses/` | `assets/{pieces,textures,licenses}/` |
| **Port** | `archive/web-app-2026-12-06:app/src/personal/insights.rs` (+ its 8 unit tests) | `crates/chess-core/src/insights.rs` — adapted to native `chesscom_games` + `game_analyses` tables (zero web/auth/coach coupling). |
| **Port** | `archive/web-app-2026-12-06` `whisper-cli` timeout/cancel helper & opening names (`native/ui/opening-names.js` or TSV table) | `crates/chess-audio/src/whisper.rs` and `crates/chess-core/src/openings.rs`. |
| **Drop** | `app/` (web server, Askama, Stockfish WASM, 334 PNGs, deploy files) | Never enters new git history. |
| **Drop** | `native/ui/*.js`, `*.html`, `*.css`, `native/desktop/`, `native/tests/*.{mjs,cjs}` | Replaced by GTK 4 / Libadwaita + Relm4. |
| **Drop** | `SpeechNotes.swift`, `bundle.py`, `Info.plist`, `bulk_checkpoint.py`, `repair_exports.py`, `finalize_import.py` | Replaced by `chess-audio` + `PKGBUILD`. |
| **Drop** | `navigation/*.bend` + 2.7 GB Lean toolchain | Replaced by plain Rust state-transition & property tests. |
| **Drop** | `research/`, `extracted/`, `analysis/`, root `.msi`/`.exe` | Stays out of the fresh repo. |

---

## 4. Screen Wireframes & Responsive Layout

### 4.1 App Shell (`AdwApplicationWindow` + Slim Header + 4-Hub Rail)

```text
+----------------------------------------------------------------------------------+
| [≡]  Chess Study        [Study | Games | Train | Repertoire]     [⌘K] [● SF] [⚙] |
+----------------------------------------------------------------------------------+
```
- **Desktop (`>= 960px`):** Compact `200px` sidebar *or* clean top `AdwViewSwitcher` in a `42px` `AdwHeaderBar` — using a **top `AdwViewSwitcher` frees the entire horizontal width for Board + Tool Pane**, which works *dramatically* better on 50% Hyprland splits than a permanent left sidebar!
- **Status pill `[● SF]`:** Shows warm engine state (idle / searching / unset — click opens Engine settings).
- **`[⌘K]` (`Ctrl+K`):** Opens the Command Palette from anywhere.
- **Background jobs** (Chess.com sync, batch review, Gym tactics discovery, PGN import): shown as a single slim, dismissible progress banner or popover indicator in the header with a **Stop** button — never hijacking the active page.
- **No breadcrumbs, no marketing `<h1>` + subtitle, no footer tagline.**

---

### 4.2 Hub 1 — Study (Unified Board Workspace)

Replaces `Explore`, `Analysis`, `Game review`, and `Play vs engine`. One board; switch the right-pane tab without losing your game, branch, or position.

```text
+----------------------------------------------------------------------------------+
|  Chess Study       [• Study] [Games] [Train] [Repertoire]        [⌘K] [● SF] [⚙] |
+--------------------------------------+-------------------------------------------+
|  ○ Carlsen, M. (2830)       [0-1]    | [Moves] [Explorer] [Engine] [Review]      |
|  +-+ +----------------------------+  |-------------------------------------------|
|  | | | r  n  b  q  k  b  .  r     |  | 1.  e4      e5          [B90 Sicilian] ?  |
|  |+| | p  p  p  p  .  p  p  p     |  | 2.  Nf3     Nc6                           |
|  |1| | .  .  .  .  .  n  .  .     |  | 3.  Bb5     a6                            |
|  |.| | .  .  .  .  p  .  .  .     |  |     (3... Nf6 4. O-O Nxe4)                |
|  |2| | .  .  .  .  P  .  .  .     |  | 4.  Ba4     Nf6                           |
|  | | | .  .  .  .  .  N  .  .     |  | 5.  O-O     Be7                           |
|  | | | P  P  P  P  .  P  P  P     |  |                                           |
|  | | | R  N  B  Q  K  B  .  R     |  | ── Note at current move ────────────────  |
|  +-+ +----------------------------+  | Keep pressure on e5 before c3.            |
|  ● Kasparov, G. (2812)        [⇅]    |                                           |
|                                      | ── Personal record (if linked) ─────────  |
|  [|◀] [◀] [▶] [▶|]   [Eval] [•••]    | As White: 9 / 14 (64%)  [█████▓░░░░]      |
+--------------------------------------+-------------------------------------------+
```

- **Secondary board actions** (`Set FEN`, `New board`, `Export PGN`, `Save line to repertoire`, `Play vs engine`, `Guess moves from this game`) live inside `[•••]` *and* `Ctrl+K`.
- **Tab contents:**
  - **`Moves`:** Clean two-column mainline + indented variations, inline NAG symbols, subtle grade dot when a saved review exists, compact personal record bar when relevant.
  - **`Explorer`:** **Single** source dropdown (`Masters` / `My Chess.com` / custom DB) + scope pill (`Position` | `Opening ECO`). Clean continuation table (`Move · Games · W/D/L bar`) + virtualized matching games list below.
  - **`Engine`:** On/Off toggle switch (`e`), MultiPV selector (`1` / `2` / `3`), depth/eval readout, clickable PV lines (preview/append to board), and inline `Play from here` chip (side + Elo cap).
  - **`Review`:** Opens directly to **eval graph (`-6..+6`) + 3–5 Key Moments** cards (biggest win% swings, missed wins, brilliance proofs — click jumps straight to pre-move ply). Full move-grade counts & accuracy table sit inside a collapsed `Details` expander. If unreviewed: single calm `Review this game` button.
- **When jumped into from Train / Games:** A crisp 1-line back pill appears above the board (`← Back to Gym`), restoring exact position, orientation, and session state (with hidden exercise moves stripped while studying!).

---

### 4.3 Hub 2 — Games (Personal + Reference Library & Analytics)

Replaces the 9-card endless scroll in `personal.js`, plus `library` and `scout`, plus adds **Insights**.

```text
+----------------------------------------------------------------------------------+
|  Chess Study       [Study] [• Games] [Train] [Repertoire]        [⌘K] [● SF] [⚙] |
+----------------------------------------------------------------------------------+
|  [Games] [Overview] [Openings] [Insights] [Scout]              [Sync ↻] [Import] |
+----------------------------------------------------------------------------------+
|  [DB: Chess.com · alice ▾] [All speeds ▾] [Both sides ▾] [Search…]  [Filters ▾] |
+----------------------------------------------------------------------------------+
|  ✓  White vs bob_chess       Rapid · 1-0 · 38m · Sicilian Najdorf   Today   [•••]|
|     Black vs kramnik_fan     Blitz · 0-1 · 29m · Queen's Gambit     2d ago  [•••]|
|  ✓  White vs tactic_bot      Rapid · ½-½ · 54m · Ruy Lopez          3d ago  [•••]|
|  ...  (virtualized gtk::ColumnView / ListView — instant on 100k+ games)          |
+----------------------------------------------------------------------------------+
```

- **`Filters ▾` popover:** Elo min/max, ECO range, date range, result, rated/casual, move count min/max, include variations. Active filters appear as removable inline chips.
- **Tab contents:**
  - **`Games`:** Single-click row opens game directly in **Study** (jumps to `Review` tab if already reviewed, `Moves` if not). `[•••]` menu: `Open in Study`, `Review with engine`, `Guess moves`, `Explore opening`. Multi-select batch action: `Review selected (up to 10)`.
  - **`Overview`:** **4 headline KPI cards** (`Games`, `Score + W/D/L bar`, `Rating`, `Avg CP Loss / Accuracy`) + **1 chart card** with segmented switch (`Rating` | `Accuracy` | `Activity`). Breakdown tables (`By time`, `By colour`, `Termination`, `Weekday`) live inside a secondary switcher below — never all open at once.
  - **`Openings`:** Sortable `ColumnView` grouped by major family (with toggle for exact ECO/name), separate White/Black rows, `tabular-nums`, inline W/D/L bar, opening-exit pill, and min-games spinner.
  - **`Insights`** *(ported from web archive)*: Coverage strip (`112 / 200 recent games reviewed · [Review next 40]`), split cleanly into:
    1. **Opening Strength** (ranked by Wilson 95% lower bound: *Consistent strength* / *Promising* / *Worth reviewing*, with `?` popover explaining sample thresholds).
    2. **Recurring Mistakes** (≥ 2 distinct games, transposition-matched, clickable example pills that jump straight to `Study → Review` at the exact pre-move ply).
  - **`Scout`:** Saved latest-40 snapshot selector + `[New scout report]`, leading with concise strength/leak takeaways and opening-exit highlights; detailed conversion/recovery/time-pressure metrics collapsed by default.

---

### 4.4 Hub 3 — Train (Distraction-Free Practice)

Replaces `Training gym`, `Training room`, and `Session reviews`.

```text
+----------------------------------------------------------------------------------+
|  Chess Study       [Study] [Games] [• Train] [Repertoire]        [⌘K] [● SF] [⚙] |
+----------------------------------------------------------------------------------+
|  [Gym] [Guess the Move] [History]                                                |
+----------------------------------------------------------------------------------+

  Home (before starting Gym):
  +-------------------------------+   +-------------------------------+
  |  TACTICS                      |   |  BLUNDER AVOIDANCE            |
  |  Full-line forced wins from   |   |  Revisit your costly moves    |
  |  your recent games.           |   |  and find a safe alternative. |
  |                               |   |                               |
  |  14 saved · 6 unseen          |   |  31 positions · 9 unseen      |
  |  18 / 24 solved               |   |  42 / 55 solved               |
  |                               |   |                               |
  |  [Find tactics (latest 40)]   |   |  [Practise blunders]          |
  |  [Practise saved tactics]     |   |                               |
  +-------------------------------+   +-------------------------------+

  Active exercise (focus mode — minimal clutter):
  +-----------------------------------+------------------------------------+
  |         (Clean board,             |  TACTICS · White to move           |
  |          eval bar hidden          |  vs bob_chess · 18 Nov             |
  |          until answered)          |                                    |
  |                                   |  Find a strong continuation.       |
  |                                   |                                    |
  |                                   |  (After answer: verdict banner,    |
  |                                   |   played vs best, [Step solution], |
  |                                   |   [Replay], [Open in Study],       |
  |                                   |   [Next position →])               |
  |                                   |                                    |
  |  [|◀] [◀] [▶] [▶|]   [⇅]          |  Explore · Restart · Reveal        |
  +-----------------------------------+------------------------------------+
```

- **`Guess the Move`:** Game picker (popular lines + filterable database games) → clean setup dialog (side, start move, thinking timer) → **persisted session** (survives app restart!). During the `Explaining` phase, renders a sleek inline **`cpal` recorder bar** (`● Record` / waveform level meter / `■ Stop` / play preview / optional `whisper-cli` transcript chip).
- **`History`:** Past Guess-the-Move and Repertoire sessions with audio playback, transcripts, and `Export annotated PGN`.

---

### 4.5 Hub 4 — Repertoire

- Clean two-pane master-detail: chapters list (grouped `White` / `Black` with mastery progress bar & due count) → right pane shows interactive board + line tree + `[Practise chapter]` + `[Edit / Import PGN]`.
- Line drilling persists cross-run `PracticeHistory` accuracy per chapter revision in SQLite (fixing the old native bug where every practice run started from zero).

---

### 4.6 Settings (`AdwPreferencesDialog`, `Ctrl+,`)

- **Engine:** Auto-detected `/usr/bin/stockfish` toggle or custom executable chooser (validated via `xdg-desktop-portal` file dialog + executable check), default review nodes (`100k`), interactive hash/threads.
- **Speech & Audio:** Optional audio recording toggle, input device selector (`cpal` default / PipeWire source), move placement sound toggle, optional `whisper-cli` path & model picker (`tiny.en` / `base.en`).
- **Accounts & Databases:** Connect/disconnect public Chess.com profiles (with rename alias support!), auto-sync on open toggle, manage databases (`Create`, `Import PGN`, `Delete`).
- **Appearance:** Theme mode (`Follow Omarchy live` / `Fallback dark` / `Fallback light`), Board finish (**`Omarchy` flat preset** + `Oak`, `Walnut`, `Table`, `Olive`, `Slate`, `Parchment`), Piece set (`Cburnett`, `Merida`, `Chessnut`), Wood grain slider, Coordinates (`Inside` / `Outside` / `Off`).

---

### 4.7 Hyprland Narrow Tile Mode

- **`>= 960px`:** Side-by-side Board (~58%) + Tool Pane (~42%).
- **`760px – 959px`:** Header switcher compacts to icon + short label; board shrinks fluidly to keep right pane readable (`min 320px`).
- **`< 760px` (vertical/half-screen tile):** `AdwBreakpoint` stacks Board on top (square-clamped to viewport width/55% height) and tabbed Tool Pane smoothly below — zero horizontal overflow.

---

## 5. Omarchy Live Theming (`chess-theme`)

1. **Standard GTK 4 / Libadwaita chrome:** Automatically inherits `~/.config/gtk-4.0/gtk.css` (generated by Omarchy's `omarchy-theme-set`).
2. **`colors.toml` lookup order:**
   1. `$OMARCHY_THEME_DIR/colors.toml` (override for testing)
   2. `~/.config/omarchy/current/theme/colors.toml`
   3. `~/.local/state/omarchy/current/theme/colors.toml`
   4. Built-in fallback palette (warm dark/light pair) when running outside Omarchy
   - Checks sibling `light.mode` file (and falls back to background luminance) to set `adw::StyleManager::color_scheme()`.
3. **Flexible key parser:** Handles both flat top-level keys and `[colors]` tables (`background`, `foreground`, `accent`, `cursor`, `selection_background`, `color0..color15` / named ANSI colors `black`, `red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white` + `bright_*`).
4. **Semantic mapping for chess visuals:**
   - **Surfaces:** 3 gentle elevations derived by mixing `background` ↔ `foreground` (4%, 8%, 14%) + hairline borders at 16% alpha.
   - **Omarchy board preset:** Light/dark squares tinted subtly from `background`, `foreground`, and `accent` with contrast clamped to stay comfortable for long calculation (classic wood presets remain unchanged if selected).
   - **Move grades & charts:** `Brilliant` → `cyan`, `Great` → `blue`, `Best`/`Excellent` → `green`, `Good` → muted `green`/`foreground`, `Inaccuracy` → `yellow`, `Mistake` → orange (`mix(yellow, red)`), `Blunder` → `red`.
   - **Eval bar:** Crisp monochrome light/dark split using theme foreground/background tint so it never clashes.
5. **Live reload (zero restart):**
   - `notify` watches the active `current/` directory (handling symlink swaps cleanly, debounced 100 ms).
   - Also traps `SIGUSR1` so users can drop a 1-line hook in `~/.config/omarchy/hooks/theme-set`:
     ```sh
     #!/bin/sh
     pkill -USR1 -x chess-study 2>/dev/null || true
     ```

---

## 6. Explicit Typed State Machines

Every workflow that was previously stringly-typed or spread across JS booleans becomes a typed Rust `enum` with monotonic generation IDs (`u64`) to drop stale async completions automatically:

| Machine | States (`enum`) | Persistence & Key Guarantees |
| --- | --- | --- |
| **`EngineWorker`** | `Idle` · `Analyzing { gen, request }` · `Stopping { gen }` | Separate channels for interactive `analyze`, auto `eval_bar` (220 ms debounce), `master_reveal`, and batch jobs — zero cross-feature cancellation collisions. |
| **`GymAttempt`** | `Choosing { cursor }` · `Checking { uci }` · `Complete { feedback }` · `Failed { error }` · `Unavailable` | Typed Rust enum mapped to SQLite `CHECK`. Separate `avoidance` vs `tactics` grading (no ply-0 inaccuracy pass in tactics). Unscored replays via `replay_of`. |
| **`GymDiscovery`** | `Idle` · `Searching { gen, done, total, saved }` · `Complete { done, saved }` · `Failed { error }` | `gym_tactic_sources` keyed by `(owner, source_key, revision, engine_sha256)`. Only counts newly saved tactics. |
| **`MasterTraining`** | `PickingGame` · `OpponentMove { node }` · `Thinking { node, deadline }` · `Choosing { node }` · `Explaining { node, guess, audio }` · `Feedback { entry }` · `Complete` | **Persisted in SQLite** (`master_sessions` table) — closing or restarting the app resumes cleanly instead of losing active work. |
| **`AudioRecorder`** | `Idle` · `Recording { path, started, level }` · `Finalizing` · `Ready { path, duration }` · `Error { message }` | Single `cpal` stream guard (double-click impossible); validates `Explaining` phase before opening file; cleans up superseded unrevealed WAVs on re-record. |
| **`TranscriptionJob`** | `None` · `Queued` · `Running { recording_id }` · `Ready { text }` · `Failed { error }` | Cancellable `whisper-cli` child process with 120 s timeout; atomic `BEGIN IMMEDIATE` transcript write (`update_review_transcript`). |
| **`DatabaseJob`** | `Idle` · `Syncing { account, progress }` · `ImportingPgn { collection, progress }` · `ReviewingBatch { done, total }` · `Scouting { report_id, done, total }` | One explicit enum eliminates overlapping `syncing`/`analyzing` TOCTOU flags; background refresh updates data in place without blanking scroll position. |

---

## 7. Keyboard-First Controls

| Key | Context | Action |
| --- | --- | --- |
| `Ctrl+K` | Global | Open Command Palette |
| `Ctrl+1` .. `Ctrl+4` | Global | Switch hub (`Study`, `Games`, `Train`, `Repertoire`) |
| `Ctrl+,` | Global | Open Settings (`AdwPreferencesDialog`) |
| `←` / `→` or `h` / `l` | Board active (not typing) | Previous / next move |
| `↑` / `↓` or `Home` / `End` | Board active | First / last position (or cycle variation when at branch) |
| `f` | Board active | Flip board orientation |
| `e` | Study | Toggle live engine evaluation |
| `Tab` → arrows → `Space`/`Enter` | Board grid | Single-Tab-stop roving focus & keyboard move entry |
| `Escape` | Anywhere | Cancel piece selection / close popover / close palette (one layer per press) |
| `/` | Games / Openings | Focus search box |
| `?` | Global | Show keyboard shortcuts sheet (`AdwShortcutsDialog`) |

---

## 8. Audio & Optional `whisper-cli` Pipeline (`chess-audio`)

- **Recording:** `cpal` captures from default PipeWire/ALSA input → resamples cleanly with linear/windowed-sinc filter to **16 kHz mono `i16`** → streams chunks through a bounded channel to a writer thread writing WAV (`hound`) to `~/.local/share/chess-study/audio/<id>.wav` (atomic temp-file + rename on stop, 32 MiB cap, live RMS peak sent to UI at 20 Hz for subtle level meter).
- **Transcription (strictly optional):** If `whisper-cli` and a configured `ggml-*.bin` model exist, spawns `whisper-cli -m <model> -f <wav> -nt -np -t 2 -l en` (language configurable in Settings, not hardcoded `en-GB`!) with 120 s timeout and cancellation support. If absent, the audio note still saves and plays back cleanly without errors.
- **Move tap sound:** Synthesizes the same brief, soft muted-wood tap PCM buffer in memory (zero audio asset files, optional toggle in Settings).

---

## 9. Packaging & Development Workflow

- **XDG paths:**
  - Data / DB / audio: `$CHESS_STUDY_DATA` → `$XDG_DATA_HOME/chess-study/` → `~/.local/share/chess-study/`
  - Config: `$XDG_CONFIG_HOME/chess-study/config.toml` → `~/.config/chess-study/config.toml`
- **Arch `PKGBUILD`:** Builds `cargo build --release --locked`, installs `/usr/bin/chess-study`, `.desktop` file (so Walker picks it up immediately), icon, and licenses. `depends=('gtk4' 'libadwaita' 'curl')`, `optdepends=('stockfish: local UCI engine analysis' 'whisper.cpp: optional on-device voice note transcription')`.
- **Cross-machine workflow:**
  - On **this macOS arm64 machine**, we can scaffold the entire repo, port `chess-core` + `insights.rs` + `chess-theme` + `chess-audio` + `chess-app`, and run full tests for `chess-core` and `chess-theme` (plus `gtk4`/`libadwaita` only if Homebrew `gtk4` + `libadwaita` are installed — otherwise we also include a GitHub Actions workflow compiling the GTK 4 binary on Linux!).
  - On **your Omarchy machine**, clone/pull and run `makepkg -si` (or `cargo run --release`).

---

## 10. Phased Delivery Roadmap

1. **Milestone 1 — Repo Scaffold, `chess-core` & `chess-theme` (testable on macOS immediately):**
   - Initialize `~/code/omarchy/chess-app`, copy & clean `chess-core` (strip `Database2022` hardcodes, unify `clock()` / piece values, add v16 migration for persisted `master_sessions` + `repertoire_progress` + Chess.com `aliases`).
   - Port `insights.rs` + its 8 tests from `archive/web-app-2026-12-06`.
   - Build `chess-theme` (`colors.toml` parser, `light.mode`, semantic derivation, CSS generator, `notify` + `SIGUSR1` watcher) + unit tests against real Omarchy palettes (Tokyo Night, Gruvbox, Catppuccin, Everforest, light theme).
   - Build `chess-audio` (`cpal` recorder, WAV playback, soft tap synth, cancellable `whisper-cli` wrapper).
2. **Milestone 2 — GTK 4 / Libadwaita Shell + Custom Board + Study Hub:**
   - Root `AdwApplicationWindow`, compact top `AdwViewSwitcher`, `Ctrl+K` command palette, `AdwBreakpoint` narrow Hyprland tiling layout.
   - HiDPI custom board widget (`resvg` cached SVG piece textures, drag-and-drop, click-to-move, keyboard roving cursor, promotion popover, arrow/last-move highlights, Omarchy + wood presets) + vertical `eval_bar` + clickable variation `moves` widget.
   - `Study` hub with `Moves` · `Explorer` · `Engine` · `Review` (Key Moments + Cairo eval chart) tabs.
3. **Milestone 3 — Games Hub + Insights + Scout:**
   - Virtualized `ColumnView` games table, 1-line filter bar + `More filters` popover, single-click open & `[•••]` row actions.
   - `Overview` (4 KPIs + toggleable Cairo chart), `Openings` (White/Black grouped), `Insights` (Wilson 95% LB + recurring mistake transpositions jumping into Study), and `Scout`.
4. **Milestone 4 — Train & Repertoire Hubs + Settings:**
   - `Gym` (blunder avoidance, full-line tactics, discovery progress banner, unscored replays, focus mode).
   - `Guess the Move` (SQLite-persisted session, `cpal` inline recorder + optional `whisper-cli` transcript) + `History`.
   - `Repertoire` chapters + cross-run progress drilling.
   - `Settings` (`AdwPreferencesDialog`) with `/usr/bin/stockfish` auto-detect and live board appearance preview.
5. **Milestone 5 — Arch Packaging & Omarchy Verification:**
   - `PKGBUILD`, `.desktop` file, icon, optional `theme-set` hook, Hyprland rule snippet, and GitHub Actions Linux CI check (`cargo fmt`, `clippy`, `test`, GTK4 release build).
   - Build & smoke-test live on Omarchy with theme switching (`Super + Alt + Space`) and narrow Hyprland split tiles.
