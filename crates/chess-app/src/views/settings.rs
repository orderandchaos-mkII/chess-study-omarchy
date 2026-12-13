//! Preferences dialog (`AdwPreferencesDialog`, `Ctrl+,`) covering Engine,
//! Appearance, Audio / optional Whisper, and Accounts & Databases.

use adw::prelude::*;
use chess_state::{
    CoordMode, PieceSet, ThemeMode,
    config::{AppConfig, AppPaths},
};
use chess_theme::BoardPreset;
use gtk4::{self as gtk, gio};
use libadwaita as adw;
use std::{cell::RefCell, rc::Rc};

const PRESETS: &[(BoardPreset, &str)] = &[
    (BoardPreset::Omarchy, "Omarchy (live theme)"),
    (BoardPreset::Oak, "Oak wood"),
    (BoardPreset::Walnut, "Walnut wood"),
    (BoardPreset::Table, "Table wood"),
    (BoardPreset::Olive, "Olive"),
    (BoardPreset::Slate, "Slate"),
    (BoardPreset::Parchment, "Parchment"),
];

pub fn show_preferences<F, G, H>(
    parent: &adw::ApplicationWindow,
    paths: &AppPaths,
    config: Rc<RefCell<AppConfig>>,
    on_config_changed: F,
    on_import_pgn: G,
    on_manage_accounts: H,
) where
    F: Fn() + 'static,
    G: Fn() + 'static,
    H: Fn() + 'static,
{
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .content_width(580)
        .content_height(560)
        .build();
    let on_changed = Rc::new(on_config_changed);
    let on_manage_accounts = Rc::new(on_manage_accounts);

    // ── Page 1: Appearance ───────────────────────────────────────────────────
    let app_page = adw::PreferencesPage::builder()
        .title("Appearance")
        .icon_name("applications-graphics-symbolic")
        .build();

    let theme_group = adw::PreferencesGroup::builder()
        .title("Theme &amp; Board")
        .description("Follows Omarchy's active colors.toml (~/.local/state/omarchy/current/theme) and SIGUSR1 live.")
        .build();

    let theme_modes =
        gtk::StringList::new(&["Follow Omarchy live", "Fallback dark", "Fallback light"]);
    let theme_row = adw::ComboRow::builder()
        .title("Theme mode")
        .model(&theme_modes)
        .selected(match config.borrow().theme_mode {
            ThemeMode::FollowOmarchy => 0,
            ThemeMode::FallbackDark => 1,
            ThemeMode::FallbackLight => 2,
        })
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        theme_row.connect_selected_notify(move |row| {
            let mode = match row.selected() {
                1 => ThemeMode::FallbackDark,
                2 => ThemeMode::FallbackLight,
                _ => ThemeMode::FollowOmarchy,
            };
            config.borrow_mut().theme_mode = mode;
            on_changed();
        });
    }
    theme_group.add(&theme_row);

    let preset_labels: Vec<&str> = PRESETS.iter().map(|(_, l)| *l).collect();
    let preset_model = gtk::StringList::new(&preset_labels);
    let current_preset_idx = PRESETS
        .iter()
        .position(|(p, _)| *p == config.borrow().board_preset)
        .unwrap_or(0) as u32;
    let preset_row = adw::ComboRow::builder()
        .title("Board finish")
        .model(&preset_model)
        .selected(current_preset_idx)
        .build();
    theme_group.add(&preset_row);

    let piece_labels: Vec<&str> = PieceSet::ALL.iter().map(|s| s.label()).collect();
    let piece_model = gtk::StringList::new(&piece_labels);
    let current_piece_idx = PieceSet::ALL
        .iter()
        .position(|s| *s == config.borrow().piece_set)
        .unwrap_or(0) as u32;
    let piece_row = adw::ComboRow::builder()
        .title("Piece set")
        .model(&piece_model)
        .selected(current_piece_idx)
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        piece_row.connect_selected_notify(move |row| {
            if let Some(&set) = PieceSet::ALL.get(row.selected() as usize) {
                config.borrow_mut().piece_set = set;
                on_changed();
            }
        });
    }
    theme_group.add(&piece_row);

    let is_textured = |preset: BoardPreset| {
        matches!(
            preset,
            BoardPreset::Oak | BoardPreset::Walnut | BoardPreset::Table
        )
    };
    let grain_row = adw::ActionRow::builder()
        .title("Wood grain texture")
        .subtitle("Applies to Oak, Walnut, and Table board finishes")
        .sensitive(is_textured(config.borrow().board_preset))
        .build();
    let grain_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
    grain_scale.set_width_request(150);
    grain_scale.set_draw_value(false);
    grain_scale.set_value(config.borrow().wood_grain);
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        grain_scale.connect_value_changed(move |scale| {
            config.borrow_mut().wood_grain = scale.value();
            on_changed();
        });
    }
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        let grain_row_ref = grain_row.clone();
        preset_row.connect_selected_notify(move |row| {
            if let Some((preset, _)) = PRESETS.get(row.selected() as usize) {
                config.borrow_mut().board_preset = *preset;
                grain_row_ref.set_sensitive(is_textured(*preset));
                on_changed();
            }
        });
    }
    grain_row.add_suffix(&grain_scale);
    theme_group.add(&grain_row);

    let coord_labels: Vec<&str> = CoordMode::ALL.iter().map(|c| c.label()).collect();
    let coord_model = gtk::StringList::new(&coord_labels);
    let current_coord_idx = CoordMode::ALL
        .iter()
        .position(|c| *c == config.borrow().coords)
        .unwrap_or(0) as u32;
    let coord_row = adw::ComboRow::builder()
        .title("Board coordinates")
        .model(&coord_model)
        .selected(current_coord_idx)
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        coord_row.connect_selected_notify(move |row| {
            if let Some(&mode) = CoordMode::ALL.get(row.selected() as usize) {
                config.borrow_mut().coords = mode;
                on_changed();
            }
        });
    }
    theme_group.add(&coord_row);
    app_page.add(&theme_group);

    let train_group = adw::PreferencesGroup::builder()
        .title("Training")
        .description("Pacing rules for deliberate calculation practice.")
        .build();
    let think_row = adw::SpinRow::with_range(0.0, 600.0, 15.0);
    think_row.set_title("Guess the Move thinking timer (seconds)");
    think_row.set_subtitle("Board stays locked until this countdown finishes (0 = no wait)");
    think_row.set_value(config.borrow().guess_think_seconds.min(600) as f64);
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        think_row.connect_value_notify(move |row| {
            config.borrow_mut().guess_think_seconds = row.value().round().clamp(0.0, 600.0) as u64;
            on_changed();
        });
    }
    train_group.add(&think_row);
    app_page.add(&train_group);
    dialog.add(&app_page);

    // ── Page 2: Engine ───────────────────────────────────────────────────────
    let engine_page = adw::PreferencesPage::builder()
        .title("Engine")
        .icon_name("system-run-symbolic")
        .build();
    let engine_group = adw::PreferencesGroup::builder()
        .title("Local UCI Engine")
        .description("Uses warm persistent UCI sessions for interactive evaluation and reviews.")
        .build();

    let detected_text = chess_core::engine::detect_stockfish()
        .map(|p| format!("Detected: {}", p.display()))
        .unwrap_or_else(|| "Not found (install stockfish on PATH or pick a binary below)".into());
    let auto_row = adw::SwitchRow::builder()
        .title("Auto-detect Stockfish")
        .subtitle(detected_text)
        .use_markup(false)
        .active(config.borrow().engine_auto_detect)
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        auto_row.connect_active_notify(move |row| {
            config.borrow_mut().engine_auto_detect = row.is_active();
            on_changed();
        });
    }
    engine_group.add(&auto_row);

    let current_custom = config
        .borrow()
        .engine_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "None selected".into());
    let custom_row = adw::ActionRow::builder()
        .title("Custom UCI executable")
        .subtitle(current_custom)
        .use_markup(false)
        .build();
    let choose_btn = gtk::Button::builder()
        .label("Choose…")
        .valign(gtk::Align::Center)
        .build();
    let clear_btn = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text("Clear custom engine path")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let parent = parent.clone();
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        let custom_row_ref = custom_row.clone();
        choose_btn.connect_clicked(move |_| {
            let picker = gtk::FileDialog::builder()
                .title("Select UCI Engine Executable")
                .build();
            let config = Rc::clone(&config);
            let on_changed = Rc::clone(&on_changed);
            let custom_row_ref = custom_row_ref.clone();
            picker.open(Some(&parent), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    if chess_core::engine::is_executable(&path) {
                        custom_row_ref.set_subtitle(&path.display().to_string());
                        config.borrow_mut().engine_path = Some(path);
                        on_changed();
                    } else {
                        custom_row_ref.set_subtitle("Selected file is not executable");
                    }
                }
            });
        });
    }
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        let custom_row_ref = custom_row.clone();
        clear_btn.connect_clicked(move |_| {
            config.borrow_mut().engine_path = None;
            custom_row_ref.set_subtitle("None selected");
            on_changed();
        });
    }
    custom_row.add_suffix(&choose_btn);
    custom_row.add_suffix(&clear_btn);
    engine_group.add(&custom_row);

    let nodes_row = adw::SpinRow::with_range(
        5_000.0,
        chess_core::engine::MAX_ENGINE_NODES as f64,
        10_000.0,
    );
    nodes_row.set_title("Interactive search nodes");
    nodes_row.set_subtitle("Higher values analyze deeper before settling");
    nodes_row.set_value(config.borrow().engine_nodes as f64);
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        nodes_row.connect_value_notify(move |row| {
            config.borrow_mut().engine_nodes = row.value().round().max(5_000.0) as u64;
            on_changed();
        });
    }
    engine_group.add(&nodes_row);

    engine_page.add(&engine_group);
    dialog.add(&engine_page);

    // ── Page 3: Audio & Speech ───────────────────────────────────────────────
    let audio_page = adw::PreferencesPage::builder()
        .title("Audio")
        .icon_name("audio-input-microphone-symbolic")
        .build();
    let audio_group = adw::PreferencesGroup::builder()
        .title("Sound &amp; Voice Notes")
        .description("Omarchy Superwhisper dictation works automatically on comment textareas; whisper-cli is an optional fallback.")
        .build();

    let sound_row = adw::SwitchRow::builder()
        .title("Move placement sound")
        .subtitle("Soft synthesized muted-wood tap on move and capture")
        .active(config.borrow().move_sound)
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        sound_row.connect_active_notify(move |row| {
            config.borrow_mut().move_sound = row.is_active();
            on_changed();
        });
    }
    audio_group.add(&sound_row);

    let rec_row = adw::SwitchRow::builder()
        .title("Enable voice note recording")
        .subtitle("Records 16 kHz mono WAV during Guess the Move")
        .active(config.borrow().record_audio)
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        rec_row.connect_active_notify(move |row| {
            config.borrow_mut().record_audio = row.is_active();
            on_changed();
        });
    }
    audio_group.add(&rec_row);

    let backend_row = adw::ActionRow::builder()
        .title("Audio backend")
        .subtitle(crate::audio::audio_backend_summary())
        .use_markup(false)
        .build();
    audio_group.add(&backend_row);

    let sw_status = crate::superwhisper::detect_superwhisper()
        .map(|p| format!("Detected: {}", p.display()))
        .unwrap_or_else(|| "Not installed (Omarchy voice-to-text)".into());
    let sw_row = adw::ActionRow::builder()
        .title("Superwhisper")
        .subtitle(sw_status)
        .use_markup(false)
        .build();
    audio_group.add(&sw_row);

    let whisper_status = chess_audio::detect_whisper()
        .map(|p| format!("Detected: {}", p.display()))
        .unwrap_or_else(|| "Not installed (optional: whisper.cpp)".into());
    let whisper_row = adw::ActionRow::builder()
        .title("whisper-cli")
        .subtitle(whisper_status)
        .use_markup(false)
        .build();
    audio_group.add(&whisper_row);

    let model_sub = config
        .borrow()
        .whisper_model
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "None selected (e.g. ggml-tiny.en.bin)".into());
    let model_row = adw::ActionRow::builder()
        .title("Whisper model file")
        .subtitle(model_sub)
        .use_markup(false)
        .build();
    let pick_model_btn = gtk::Button::builder()
        .label("Choose…")
        .valign(gtk::Align::Center)
        .build();
    let clear_model_btn = gtk::Button::builder()
        .label("Clear")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let parent_ref = parent.clone();
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        let row_ref = model_row.clone();
        pick_model_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Whisper GGML models (*.bin)"));
            filter.add_suffix("bin");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let fd = gtk::FileDialog::builder()
                .title("Select Whisper GGML model")
                .filters(&filters)
                .build();
            let config = Rc::clone(&config);
            let on_changed = Rc::clone(&on_changed);
            let row_ref = row_ref.clone();
            fd.open(Some(&parent_ref), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    row_ref.set_subtitle(&path.display().to_string());
                    config.borrow_mut().whisper_model = Some(path);
                    on_changed();
                }
            });
        });
    }
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        let row_ref = model_row.clone();
        clear_model_btn.connect_clicked(move |_| {
            config.borrow_mut().whisper_model = None;
            row_ref.set_subtitle("None selected (e.g. ggml-tiny.en.bin)");
            on_changed();
        });
    }
    model_row.add_suffix(&pick_model_btn);
    model_row.add_suffix(&clear_model_btn);
    audio_group.add(&model_row);

    let lang_row = adw::EntryRow::builder()
        .title("Transcription language (e.g. en, auto, es)")
        .text(config.borrow().whisper_language.clone())
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        lang_row.connect_changed(move |row| {
            let v = row.text().trim().to_string();
            if chess_audio::is_valid_language(&v) {
                config.borrow_mut().whisper_language = v;
                on_changed();
            }
        });
    }
    audio_group.add(&lang_row);

    audio_page.add(&audio_group);
    dialog.add(&audio_page);

    // ── Page 4: Data & Databases ─────────────────────────────────────────────
    let data_page = adw::PreferencesPage::builder()
        .title("Data")
        .icon_name("drive-harddisk-symbolic")
        .build();
    let db_group = adw::PreferencesGroup::builder()
        .title("Storage")
        .description("Compatible with existing study.sqlite (v15+) via $CHESS_STUDY_DATA.")
        .build();
    let db_path_row = adw::ActionRow::builder()
        .title("SQLite database")
        .subtitle(paths.database.display().to_string())
        .use_markup(false)
        .build();
    let import_btn = gtk::Button::builder()
        .label("Import PGN…")
        .valign(gtk::Align::Center)
        .build();
    {
        let dialog_ref = dialog.clone();
        import_btn.connect_clicked(move |_| {
            dialog_ref.close();
            on_import_pgn();
        });
    }
    db_path_row.add_suffix(&import_btn);
    db_group.add(&db_path_row);

    let accounts = chess_core::chesscom::accounts(&paths.database)
        .map(|rows| chess_state::games::parse_accounts(&rows))
        .unwrap_or_default();
    let acct_group = adw::PreferencesGroup::builder()
        .title("Chess.com Profiles")
        .description("Public read-only sync with rename alias support.")
        .build();
    let acct_summary = if accounts.is_empty() {
        "No accounts linked".into()
    } else {
        accounts
            .iter()
            .map(|a| {
                if a.connected {
                    format!("{} ({} games)", a.username, a.games)
                } else {
                    format!("{} (disconnected)", a.username)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let acct_row = adw::ActionRow::builder()
        .title("Linked accounts")
        .subtitle(acct_summary)
        .use_markup(false)
        .build();
    let manage_btn = gtk::Button::builder()
        .label("Manage…")
        .valign(gtk::Align::Center)
        .build();
    {
        let dialog_ref = dialog.clone();
        manage_btn.connect_clicked(move |_| {
            dialog_ref.close();
            on_manage_accounts();
        });
    }
    acct_row.add_suffix(&manage_btn);
    acct_group.add(&acct_row);
    data_page.add(&acct_group);

    let lichess_group = adw::PreferencesGroup::builder()
        .title("Lichess Masters Explorer")
        .description("Works without a token by default. Add an optional free personal token only if Lichess asks to authenticate.")
        .build();
    let token_row = adw::PasswordEntryRow::builder()
        .title("Personal API token (optional)")
        .text(config.borrow().lichess_token.as_deref().unwrap_or(""))
        .build();
    {
        let config = Rc::clone(&config);
        let on_changed = Rc::clone(&on_changed);
        token_row.connect_changed(move |row| {
            let trimmed = row.text().trim().to_string();
            config.borrow_mut().lichess_token = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
            on_changed();
        });
    }
    lichess_group.add(&token_row);
    data_page.add(&lichess_group);

    let collections = chess_core::store::collections(&paths.database).unwrap_or_default();
    let list_group = adw::PreferencesGroup::builder().title("Databases").build();
    if collections.is_empty() {
        list_group.add(
            &adw::ActionRow::builder()
                .title("No databases yet")
                .subtitle("Import a PGN file or connect a public Chess.com profile above")
                .build(),
        );
    } else {
        for (name, count) in collections {
            let row = adw::ActionRow::builder()
                .title(name)
                .use_markup(false)
                .build();
            let count_lbl = gtk::Label::builder()
                .label(format!("{count} games"))
                .css_classes(["dim-label", "tabular-nums"])
                .valign(gtk::Align::Center)
                .build();
            row.add_suffix(&count_lbl);
            list_group.add(&row);
        }
    }
    data_page.add(&db_group);
    data_page.add(&list_group);
    dialog.add(&data_page);

    dialog.present(Some(parent));
}
