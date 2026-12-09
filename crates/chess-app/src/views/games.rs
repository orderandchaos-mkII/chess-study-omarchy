//! **Games** hub (`Ctrl+2`): personal & reference library browser, 4-KPI Overview
//! with Cairo trend chart and single breakdown switcher, sortable White/Black
//! Openings table, Repertoire Insights (Wilson 95% LB + transposition mistake
//! patterns), and saved latest-40 Scout reports + Chess.com account manager.

use crate::widgets::charts::{TrendChartWidget, wdl_bar_widget};
use adw::prelude::*;
use chess_core::{insights::Opening as InsightOpening, store::GameSummary};
use chess_state::games::{
    BreakdownDrilldown, BreakdownKind, ChesscomAccount, DateRangePreset, FilterChipKey, GamesState,
    GamesTab, MAX_BATCH_SELECT, OpeningSort, OverviewChartMode, TakeawayTone, format_unix_date,
    parse_opening_rows, parse_overview_stats, parse_scout_moments, parse_scout_takeaways,
    score_percent, title_case,
};
use chess_theme::OmarchyPalette;
use gtk4 as gtk;
use libadwaita as adw;
use serde_json::Value as Json;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Debug, Default)]
pub struct AdvancedFiltersInput {
    pub result: Option<String>,
    pub eco_from: String,
    pub eco_to: String,
    pub date_from: String,
    pub date_to: String,
    pub min_elo: Option<i64>,
    pub max_elo: Option<i64>,
    pub min_moves: Option<i64>,
    pub max_moves: Option<i64>,
    pub rated: Option<bool>,
    pub event: String,
    pub variations: bool,
}

/// Actions emitted by `GamesView` back into `AppRuntime`.
#[derive(Clone, Debug)]
pub enum GamesAction {
    SwitchTab(GamesTab),
    SelectDatabase(String),
    ToggleSpeed {
        speed: String,
        active: bool,
    },
    ClearSpeeds,
    SetSide(Option<String>),
    SearchChanged(String),
    ApplyAdvanced(Box<AdvancedFiltersInput>),
    RemoveChip(FilterChipKey),
    ClearAllFilters,
    PrevPage,
    NextPage,
    ToggleSelect(i64),
    ClearSelection,
    OpenGame {
        game_id: i64,
        node: usize,
        open_review: bool,
    },
    OpenGameAtPly {
        game_id: i64,
        ply: usize,
        before: bool,
    },
    ReviewGame(i64),
    ReviewSelected,
    CopyGamePgn(i64),
    DeleteGame(i64),
    ImportPgn,
    OpenMastersDialog,
    OpenAccountsDialog,
    SyncActiveAccount {
        full: bool,
    },
    SetDateRangePreset(DateRangePreset),
    SetDateRange {
        date_from: String,
        date_to: String,
    },
    SetChartMode(OverviewChartMode),
    SetBreakdown(BreakdownKind),
    FilterByBreakdown {
        drilldown: BreakdownDrilldown,
        label: String,
    },
    SetOpeningsByFamily(bool),
    SetOpeningsMinGames(u64),
    SetOpeningsSort(OpeningSort),
    FilterByOpening {
        side: String,
        eco_from: Option<String>,
        eco_to: Option<String>,
        name: String,
    },
    SetInsightsByLine(bool),
    ReviewNextUnreviewed(usize),
    SelectScoutReport(i64),
    CreateScoutReport,
    AnalyzeActiveScout,
    StopScoutAnalysis,
}

#[derive(Clone, Copy, Debug)]
pub struct GamesSyncFlags {
    pub list: bool,
    pub overview: bool,
    pub openings: bool,
    pub insights: bool,
    pub scout: bool,
    pub filters: bool,
}

impl GamesSyncFlags {
    pub const ALL: Self = Self {
        list: true,
        overview: true,
        openings: true,
        insights: true,
        scout: true,
        filters: true,
    };

    pub const CHROME_ONLY: Self = Self {
        list: false,
        overview: false,
        openings: false,
        insights: false,
        scout: false,
        filters: false,
    };
}

type ActionCallback = Rc<dyn Fn(GamesAction)>;

const SPEED_OPTIONS: &[(&str, &str)] = &[
    ("Classical", "classical"),
    ("Rapid", "rapid"),
    ("Blitz", "blitz"),
    ("Bullet", "bullet"),
    ("Daily", "daily"),
];

const SIDE_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Both sides", None),
    ("White", Some("white")),
    ("Black", Some("black")),
];

const RESULT_OPTIONS: &[(&str, Option<&str>)] = &[
    ("Any result", None),
    ("White win (1-0)", Some("1-0")),
    ("Draw (½-½)", Some("1/2-1/2")),
    ("Black win (0-1)", Some("0-1")),
    ("Unfinished (*)", Some("*")),
];

const RATED_OPTIONS: &[(&str, Option<bool>)] = &[
    ("Rated & casual", None),
    ("Rated only", Some(true)),
    ("Casual only", Some(false)),
];

pub struct GamesView {
    root: gtk::Box,
    top_row: gtk::Box,
    filter_row: gtk::Box,
    tab_buttons: [(GamesTab, gtk::ToggleButton); 5],
    tab_stack: gtk::Stack,
    sync_btn: gtk::Button,
    masters_btn: gtk::Button,
    accounts_btn: gtk::Button,

    db_dropdown: gtk::DropDown,
    db_names: Rc<RefCell<Vec<String>>>,
    db_labels: RefCell<Vec<String>>,
    speed_btn: gtk::MenuButton,
    speed_checks: Vec<(&'static str, gtk::CheckButton)>,
    speed_clear_btn: gtk::Button,
    side_dropdown: gtk::DropDown,
    search_entry: gtk::SearchEntry,
    filters_btn: gtk::MenuButton,
    chips_box: gtk::FlowBox,

    // Advanced popover inputs (synced when chips are cleared externally)
    adv_result: gtk::DropDown,
    adv_rated: gtk::DropDown,
    adv_eco_from: gtk::Entry,
    adv_eco_to: gtk::Entry,
    adv_date_from: gtk::Entry,
    adv_date_to: gtk::Entry,
    adv_min_elo: gtk::Entry,
    adv_max_elo: gtk::Entry,
    adv_min_moves: gtk::Entry,
    adv_max_moves: gtk::Entry,
    adv_event: gtk::Entry,
    adv_variations: gtk::CheckButton,

    // Tab 1: Games list
    list_summary_lbl: gtk::Label,
    batch_btn: gtk::Button,
    clear_sel_btn: gtk::Button,
    prev_btn: gtk::Button,
    next_btn: gtk::Button,
    games_hdr_speed: gtk::Label,
    games_hdr_moves: gtk::Label,
    games_hdr_eco: gtk::Label,
    games_row_secondary: RefCell<Vec<gtk::Label>>,
    is_narrow: Cell<bool>,
    games_rows_box: gtk::Box,
    games_scroller: gtk::ScrolledWindow,

    // Tab 2: Overview
    overview_date_bar: gtk::Box,
    date_preset_buttons: [(DateRangePreset, gtk::ToggleButton); 6],
    overview_date_from: gtk::Entry,
    overview_date_to: gtk::Entry,
    trend_chart: TrendChartWidget,
    chart_mode_buttons: [(OverviewChartMode, gtk::ToggleButton); 3],
    breakdown_dropdown: gtk::DropDown,
    overview_kpi_flow: gtk::FlowBox,
    overview_chart_card: gtk::Box,
    overview_breakdown_box: gtk::Box,
    overview_notice_box: gtk::Box,

    // Tab 3: Openings
    openings_family_btn: gtk::ToggleButton,
    openings_exact_btn: gtk::ToggleButton,
    openings_min_spin: gtk::SpinButton,
    openings_sort_buttons: [(OpeningSort, gtk::Button); 4],
    openings_rows_box: gtk::Box,

    // Tab 4: Insights
    insights_family_btn: gtk::ToggleButton,
    insights_line_btn: gtk::ToggleButton,
    insights_body_box: gtk::Box,

    // Tab 5: Scout
    scout_dropdown: gtk::DropDown,
    scout_ids: Rc<RefCell<Vec<i64>>>,
    scout_labels: RefCell<Vec<String>>,
    scout_new_btn: gtk::Button,
    scout_analyze_btn: gtk::Button,
    scout_body_box: gtk::Box,

    dirty_list: Cell<bool>,
    dirty_overview: Cell<bool>,
    dirty_openings: Cell<bool>,
    dirty_insights: Cell<bool>,
    dirty_scout: Cell<bool>,
    syncing_ui: Rc<Cell<bool>>,
    on_action: ActionCallback,
}

impl GamesView {
    pub fn new<F>(initial: &GamesState, palette: &OmarchyPalette, on_action: F) -> Self
    where
        F: Fn(GamesAction) + 'static,
    {
        let on_action: ActionCallback = Rc::new(on_action);
        let syncing_ui = Rc::new(Cell::new(false));

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(16)
            .margin_end(16)
            .margin_top(10)
            .margin_bottom(12)
            .hexpand(true)
            .vexpand(true)
            .build();

        // ── Top Sub-Tab Strip + Sync / Accounts / Import ─────────────────────
        let top_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .build();

        let tab_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let make_tab = |tab: GamesTab| {
            let btn = gtk::ToggleButton::builder()
                .label(tab.title())
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(GamesAction::SwitchTab(tab));
                }
            });
            btn
        };
        let b_games = make_tab(GamesTab::Games);
        let b_overview = make_tab(GamesTab::Overview);
        let b_openings = make_tab(GamesTab::Openings);
        let b_insights = make_tab(GamesTab::Insights);
        let b_scout = make_tab(GamesTab::Scout);
        for b in [&b_overview, &b_openings, &b_insights, &b_scout] {
            b.set_group(Some(&b_games));
        }
        syncing_ui.set(true);
        match initial.active_tab {
            GamesTab::Games => b_games.set_active(true),
            GamesTab::Overview => b_overview.set_active(true),
            GamesTab::Openings => b_openings.set_active(true),
            GamesTab::Insights => b_insights.set_active(true),
            GamesTab::Scout => b_scout.set_active(true),
        }
        syncing_ui.set(false);
        for b in [&b_games, &b_overview, &b_openings, &b_insights, &b_scout] {
            tab_bar.append(b);
        }

        let tab_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .child(&tab_bar)
            .build();
        top_row.append(&tab_scroll);

        let right_actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .halign(gtk::Align::End)
            .build();
        let sync_btn = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Sync active Chess.com account")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            sync_btn.connect_clicked(move |_| cb(GamesAction::SyncActiveAccount { full: false }));
        }
        let masters_btn = gtk::Button::builder()
            .label("Masters")
            .tooltip_text("Pull Lichess OTB Masters games into a separate Masters database")
            .build();
        {
            let cb = Rc::clone(&on_action);
            masters_btn.connect_clicked(move |_| cb(GamesAction::OpenMastersDialog));
        }
        let accounts_btn = gtk::Button::builder()
            .label("Chess.com")
            .tooltip_text("Connect public Chess.com profile & edit rename aliases")
            .build();
        {
            let cb = Rc::clone(&on_action);
            accounts_btn.connect_clicked(move |_| cb(GamesAction::OpenAccountsDialog));
        }
        let import_btn = gtk::Button::builder()
            .label("Import PGN")
            .css_classes(["suggested-action"])
            .tooltip_text("Import a .pgn file into a database")
            .build();
        {
            let cb = Rc::clone(&on_action);
            import_btn.connect_clicked(move |_| cb(GamesAction::ImportPgn));
        }
        right_actions.append(&sync_btn);
        right_actions.append(&masters_btn);
        right_actions.append(&accounts_btn);
        right_actions.append(&import_btn);
        top_row.append(&right_actions);
        root.append(&top_row);

        // ── Shared 1-line Filter Toolbar ─────────────────────────────────────
        let filter_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();

        let db_names = Rc::new(RefCell::new(Vec::<String>::new()));
        let db_dropdown = gtk::DropDown::from_strings(&["No database"]);
        db_dropdown.set_tooltip_text(Some("Select personal or reference database"));
        {
            let names = Rc::clone(&db_names);
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            db_dropdown.connect_selected_notify(move |dd| {
                if guard.get() {
                    return;
                }
                let idx = dd.selected() as usize;
                let picked = names.borrow().get(idx).cloned();
                if let Some(name) = picked {
                    let cb = Rc::clone(&cb);
                    gtk::glib::idle_add_local_once(move || cb(GamesAction::SelectDatabase(name)));
                }
            });
        }

        let speed_pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .width_request(168)
            .build();
        speed_pop_box.append(
            &gtk::Label::builder()
                .label("Time controls")
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let mut speed_checks: Vec<(&'static str, gtk::CheckButton)> = Vec::new();
        for &(label, key) in SPEED_OPTIONS {
            let chk = gtk::CheckButton::builder()
                .label(label)
                .active(initial.filters.has_speed(key))
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            chk.connect_toggled(move |c| {
                if guard.get() {
                    return;
                }
                cb(GamesAction::ToggleSpeed {
                    speed: key.to_string(),
                    active: c.is_active(),
                });
            });
            speed_pop_box.append(&chk);
            speed_checks.push((key, chk));
        }
        speed_pop_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let speed_clear_btn = gtk::Button::builder()
            .label("All speeds")
            .css_classes(["flat"])
            .halign(gtk::Align::Start)
            .sensitive(!initial.filters.time_categories.is_empty())
            .build();
        speed_pop_box.append(&speed_clear_btn);
        let speed_popover = gtk::Popover::builder().child(&speed_pop_box).build();
        {
            let cb = Rc::clone(&on_action);
            let pop = speed_popover.clone();
            speed_clear_btn.connect_clicked(move |_| {
                pop.popdown();
                cb(GamesAction::ClearSpeeds);
            });
        }
        let speed_btn = gtk::MenuButton::builder()
            .label(initial.filters.speeds_button_label())
            .popover(&speed_popover)
            .tooltip_text(initial.filters.speeds_tooltip())
            .build();

        let side_labels: Vec<&str> = SIDE_OPTIONS.iter().map(|(l, _)| *l).collect();
        let side_dropdown = gtk::DropDown::from_strings(&side_labels);
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            side_dropdown.connect_selected_notify(move |dd| {
                if guard.get() {
                    return;
                }
                let val = SIDE_OPTIONS
                    .get(dd.selected() as usize)
                    .and_then(|(_, v)| *v)
                    .map(String::from);
                let cb = Rc::clone(&cb);
                gtk::glib::idle_add_local_once(move || cb(GamesAction::SetSide(val)));
            });
        }

        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text("Search player or opening… (/)")
            .hexpand(true)
            .width_chars(14)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            search_entry.connect_search_changed(move |entry| {
                if !guard.get() {
                    cb(GamesAction::SearchChanged(entry.text().to_string()));
                }
            });
        }

        // Advanced Filters popover
        let adv_popover = gtk::Popover::new();
        let adv_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .width_request(300)
            .build();
        let result_labels: Vec<&str> = RESULT_OPTIONS.iter().map(|(l, _)| *l).collect();
        let adv_result = gtk::DropDown::from_strings(&result_labels);
        let rated_labels: Vec<&str> = RATED_OPTIONS.iter().map(|(l, _)| *l).collect();
        let adv_rated = gtk::DropDown::from_strings(&rated_labels);
        let adv_eco_from = gtk::Entry::builder()
            .placeholder_text("A00")
            .width_chars(6)
            .hexpand(true)
            .build();
        let adv_eco_to = gtk::Entry::builder()
            .placeholder_text("E99")
            .width_chars(6)
            .hexpand(true)
            .build();
        let adv_date_from = gtk::Entry::builder()
            .placeholder_text("YYYY-MM-DD")
            .width_chars(10)
            .hexpand(true)
            .build();
        let adv_date_to = gtk::Entry::builder()
            .placeholder_text("YYYY-MM-DD")
            .width_chars(10)
            .hexpand(true)
            .build();
        let adv_min_elo = gtk::Entry::builder()
            .placeholder_text("Min")
            .width_chars(6)
            .hexpand(true)
            .build();
        let adv_max_elo = gtk::Entry::builder()
            .placeholder_text("Max")
            .width_chars(6)
            .hexpand(true)
            .build();
        let adv_min_moves = gtk::Entry::builder()
            .placeholder_text("Min")
            .width_chars(6)
            .hexpand(true)
            .build();
        let adv_max_moves = gtk::Entry::builder()
            .placeholder_text("Max")
            .width_chars(6)
            .hexpand(true)
            .build();
        let adv_event = gtk::Entry::builder()
            .placeholder_text("Tournament or event")
            .hexpand(true)
            .build();
        let adv_variations = gtk::CheckButton::with_label("Include annotated variations");

        let add_pair = |parent: &gtk::Box, title: &str, a: &gtk::Entry, b: &gtk::Entry| {
            let lbl = gtk::Label::builder()
                .label(title)
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.append(a);
            row.append(&gtk::Label::new(Some("–")));
            row.append(b);
            parent.append(&lbl);
            parent.append(&row);
        };
        adv_box.append(
            &gtk::Label::builder()
                .label("Result & game type")
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let rr_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        adv_result.set_hexpand(true);
        adv_rated.set_hexpand(true);
        rr_row.append(&adv_result);
        rr_row.append(&adv_rated);
        adv_box.append(&rr_row);
        add_pair(&adv_box, "ECO code range", &adv_eco_from, &adv_eco_to);
        add_pair(&adv_box, "Date range (UTC)", &adv_date_from, &adv_date_to);
        add_pair(&adv_box, "Elo range", &adv_min_elo, &adv_max_elo);
        add_pair(&adv_box, "Move count", &adv_min_moves, &adv_max_moves);
        adv_box.append(
            &gtk::Label::builder()
                .label("Event")
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        adv_box.append(&adv_event);
        adv_box.append(&adv_variations);

        let adv_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .margin_top(4)
            .build();
        let adv_reset_btn = gtk::Button::builder()
            .label("Reset")
            .css_classes(["flat"])
            .build();
        let adv_apply_btn = gtk::Button::builder()
            .label("Apply filters")
            .css_classes(["suggested-action"])
            .build();
        adv_btns.append(&adv_reset_btn);
        adv_btns.append(&gtk::Box::builder().hexpand(true).build());
        adv_btns.append(&adv_apply_btn);
        adv_box.append(&adv_btns);
        adv_popover.set_child(Some(&adv_box));

        {
            let cb = Rc::clone(&on_action);
            let pop = adv_popover.clone();
            let r_dd = adv_result.clone();
            let rt_dd = adv_rated.clone();
            let ef = adv_eco_from.clone();
            let et = adv_eco_to.clone();
            let df = adv_date_from.clone();
            let dt = adv_date_to.clone();
            let emin = adv_min_elo.clone();
            let emax = adv_max_elo.clone();
            let mmin = adv_min_moves.clone();
            let mmax = adv_max_moves.clone();
            let ev = adv_event.clone();
            let vars = adv_variations.clone();
            let do_apply = move || {
                let parse_i = |e: &gtk::Entry| e.text().trim().parse::<i64>().ok();
                let input = AdvancedFiltersInput {
                    result: RESULT_OPTIONS
                        .get(r_dd.selected() as usize)
                        .and_then(|(_, v)| *v)
                        .map(String::from),
                    rated: RATED_OPTIONS
                        .get(rt_dd.selected() as usize)
                        .and_then(|(_, v)| *v),
                    eco_from: ef.text().to_string(),
                    eco_to: et.text().to_string(),
                    date_from: df.text().to_string(),
                    date_to: dt.text().to_string(),
                    min_elo: parse_i(&emin),
                    max_elo: parse_i(&emax),
                    min_moves: parse_i(&mmin),
                    max_moves: parse_i(&mmax),
                    event: ev.text().to_string(),
                    variations: vars.is_active(),
                };
                pop.popdown();
                cb(GamesAction::ApplyAdvanced(Box::new(input)));
            };
            adv_apply_btn.connect_clicked(move |_| do_apply());
        }
        {
            let cb = Rc::clone(&on_action);
            let pop = adv_popover.clone();
            adv_reset_btn.connect_clicked(move |_| {
                pop.popdown();
                cb(GamesAction::ApplyAdvanced(Box::default()));
            });
        }

        let filters_btn = gtk::MenuButton::builder()
            .label("Filters")
            .popover(&adv_popover)
            .tooltip_text("More filters (ECO, Elo, date, result, length)")
            .build();

        let pair_filters = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        pair_filters.append(&speed_btn);
        pair_filters.append(&side_dropdown);
        let search_and_more = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .hexpand(true)
            .build();
        search_and_more.append(&search_entry);
        search_and_more.append(&filters_btn);

        filter_row.append(&db_dropdown);
        filter_row.append(&pair_filters);
        filter_row.append(&search_and_more);
        root.append(&filter_row);

        // Removable inline active-filter chips
        let chips_box = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .halign(gtk::Align::Start)
            .row_spacing(4)
            .column_spacing(6)
            .max_children_per_line(12)
            .visible(false)
            .build();
        root.append(&chips_box);

        // ── Main Content Stack ───────────────────────────────────────────────
        let tab_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .hhomogeneous(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        // ── Page 1: Games List ───────────────────────────────────────────────
        let games_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-surface"])
            .build();

        let list_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .build();
        let list_summary_lbl = gtk::Label::builder()
            .label("Loading games…")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        let clear_sel_btn = gtk::Button::builder()
            .label("Clear")
            .css_classes(["flat"])
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            clear_sel_btn.connect_clicked(move |_| cb(GamesAction::ClearSelection));
        }
        let batch_btn = gtk::Button::builder()
            .label("Review selected")
            .css_classes(["suggested-action"])
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            batch_btn.connect_clicked(move |_| cb(GamesAction::ReviewSelected));
        }
        let page_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked"])
            .build();
        let prev_btn = gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Previous 50 games")
            .sensitive(false)
            .build();
        let next_btn = gtk::Button::builder()
            .icon_name("go-next-symbolic")
            .tooltip_text("Next 50 games")
            .sensitive(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            prev_btn.connect_clicked(move |_| cb(GamesAction::PrevPage));
        }
        {
            let cb = Rc::clone(&on_action);
            next_btn.connect_clicked(move |_| cb(GamesAction::NextPage));
        }
        page_group.append(&prev_btn);
        page_group.append(&next_btn);
        list_bar.append(&list_summary_lbl);
        list_bar.append(&clear_sel_btn);
        list_bar.append(&batch_btn);
        list_bar.append(&page_group);
        games_page.append(&list_bar);

        // Column header rule (aligned with checkbox + fixed-width review badge)
        let hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_start(74)
            .margin_end(18)
            .margin_top(2)
            .build();
        let games_hdr_speed = col_header("SPEED", false, 0.0, 74);
        let games_hdr_moves = col_header("MOVES", false, 1.0, 48);
        let games_hdr_eco = col_header("ECO", false, 0.5, 42);
        hdr.append(&col_header("PLAYERS", true, 0.0, 0));
        hdr.append(&games_hdr_speed);
        hdr.append(&col_header("RESULT", false, 0.5, 62));
        hdr.append(&games_hdr_moves);
        hdr.append(&games_hdr_eco);
        hdr.append(&col_header("DATE", false, 1.0, 84));
        hdr.append(&gtk::Box::builder().width_request(34).build());
        games_page.append(&hdr);
        games_page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let games_rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(10)
            .build();
        let games_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&games_rows_box)
            .build();
        games_page.append(&games_scroller);
        tab_stack.add_named(&games_page, Some(GamesTab::Games.id()));

        // ── Page 2: Overview (4 KPIs + 1 Toggleable Chart + 1 Breakdown) ─────
        let overview_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(2)
            .margin_end(2)
            .margin_bottom(12)
            .build();
        let overview_notice_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .visible(false)
            .build();
        overview_box.append(&overview_notice_box);

        // Quick Date Range bar (7d | 30d | 90d | 1y | YTD | All + custom UTC range)
        let overview_date_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["chess-stat-card"])
            .build();
        let preset_grp = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Start)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let mk_preset = |preset: DateRangePreset| {
            let btn = gtk::ToggleButton::builder()
                .label(preset.label())
                .can_focus(false)
                .tooltip_text(match preset {
                    DateRangePreset::Days7 => "Last 7 days (UTC)",
                    DateRangePreset::Days30 => "Last 30 days (UTC)",
                    DateRangePreset::Days90 => "Last 90 days (UTC)",
                    DateRangePreset::Year1 => "Last 365 days (UTC)",
                    DateRangePreset::Ytd => "Year to date (UTC)",
                    DateRangePreset::All => "All games (no date limit)",
                })
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |b| {
                if guard.get() {
                    return;
                }
                if b.is_active() {
                    cb(GamesAction::SetDateRangePreset(preset));
                } else {
                    guard.set(true);
                    b.set_active(true);
                    guard.set(false);
                }
            });
            preset_grp.append(&btn);
            (preset, btn)
        };
        let p_7 = mk_preset(DateRangePreset::Days7);
        let p_30 = mk_preset(DateRangePreset::Days30);
        let p_90 = mk_preset(DateRangePreset::Days90);
        let p_1y = mk_preset(DateRangePreset::Year1);
        let p_ytd = mk_preset(DateRangePreset::Ytd);
        let p_all = mk_preset(DateRangePreset::All);
        let date_preset_buttons = [p_7, p_30, p_90, p_1y, p_ytd, p_all];

        let custom_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .hexpand(true)
            .halign(gtk::Align::End)
            .build();
        let overview_date_from = gtk::Entry::builder()
            .placeholder_text("YYYY-MM-DD")
            .tooltip_text("Start date (UTC, inclusive)")
            .width_chars(12)
            .max_width_chars(12)
            .build();
        let overview_date_to = gtk::Entry::builder()
            .placeholder_text("YYYY-MM-DD")
            .tooltip_text("End date (UTC, inclusive)")
            .width_chars(12)
            .max_width_chars(12)
            .build();
        let apply_date_btn = gtk::Button::builder()
            .label("Apply")
            .can_focus(false)
            .build();
        {
            let df = overview_date_from.clone();
            let dt = overview_date_to.clone();
            let cb = Rc::clone(&on_action);
            let trigger = move || {
                cb(GamesAction::SetDateRange {
                    date_from: df.text().to_string(),
                    date_to: dt.text().to_string(),
                });
            };
            let t1 = trigger.clone();
            apply_date_btn.connect_clicked(move |_| t1());
            let t2 = trigger.clone();
            overview_date_from.connect_activate(move |_| t2());
            overview_date_to.connect_activate(move |_| trigger());
        }
        custom_row.append(&overview_date_from);
        custom_row.append(
            &gtk::Label::builder()
                .label("–")
                .css_classes(["dim-label"])
                .build(),
        );
        custom_row.append(&overview_date_to);
        custom_row.append(&apply_date_btn);

        overview_date_bar.append(&preset_grp);
        overview_date_bar.append(&custom_row);
        overview_box.append(&overview_date_bar);

        let overview_kpi_flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(4)
            .row_spacing(10)
            .column_spacing(10)
            .build();
        overview_box.append(&overview_kpi_flow);

        // Chart card with Rating | Accuracy | Activity segmented switcher
        let overview_chart_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .css_classes(["chess-surface"])
            .build();
        let chart_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .build();
        chart_hdr.append(
            &gtk::Label::builder()
                .label("Trends")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["heading"])
                .build(),
        );
        let chart_sw = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let make_cm = |mode: OverviewChartMode| {
            let btn = gtk::ToggleButton::builder()
                .label(mode.title())
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(GamesAction::SetChartMode(mode));
                }
            });
            btn
        };
        let cm_rating = make_cm(OverviewChartMode::Rating);
        let cm_acc = make_cm(OverviewChartMode::Accuracy);
        let cm_act = make_cm(OverviewChartMode::Activity);
        cm_acc.set_group(Some(&cm_rating));
        cm_act.set_group(Some(&cm_rating));
        syncing_ui.set(true);
        cm_rating.set_active(true);
        syncing_ui.set(false);
        for b in [&cm_rating, &cm_acc, &cm_act] {
            chart_sw.append(b);
        }
        chart_hdr.append(&chart_sw);
        overview_chart_card.append(&chart_hdr);

        let trend_chart = TrendChartWidget::new(palette.clone());
        let chart_wrap = gtk::Box::builder()
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(12)
            .build();
        chart_wrap.append(trend_chart.widget());
        overview_chart_card.append(&chart_wrap);
        overview_box.append(&overview_chart_card);

        // Single Breakdown switcher card
        let bd_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-surface"])
            .build();
        let bd_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .build();
        bd_hdr.append(
            &gtk::Label::builder()
                .label("Breakdown")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["heading"])
                .build(),
        );
        let bd_labels: Vec<&str> = BreakdownKind::ALL.iter().map(|k| k.title()).collect();
        let breakdown_dropdown = gtk::DropDown::from_strings(&bd_labels);
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            breakdown_dropdown.connect_selected_notify(move |dd| {
                if guard.get() {
                    return;
                }
                if let Some(&kind) = BreakdownKind::ALL.get(dd.selected() as usize) {
                    let cb = Rc::clone(&cb);
                    gtk::glib::idle_add_local_once(move || cb(GamesAction::SetBreakdown(kind)));
                }
            });
        }
        bd_hdr.append(&breakdown_dropdown);
        bd_card.append(&bd_hdr);

        let overview_breakdown_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_start(14)
            .margin_end(14)
            .margin_bottom(12)
            .build();
        bd_card.append(&overview_breakdown_box);
        overview_box.append(&bd_card);

        let overview_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&overview_box)
            .build();
        tab_stack.add_named(&overview_scroll, Some(GamesTab::Overview.id()));

        // ── Page 3: Openings ─────────────────────────────────────────────────
        let openings_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-surface"])
            .build();
        let op_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .build();
        let op_mode_grp = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let openings_family_btn = gtk::ToggleButton::builder()
            .label("By family")
            .can_focus(false)
            .build();
        let openings_exact_btn = gtk::ToggleButton::builder()
            .label("Exact line")
            .can_focus(false)
            .build();
        openings_exact_btn.set_group(Some(&openings_family_btn));
        syncing_ui.set(true);
        openings_family_btn.set_active(true);
        syncing_ui.set(false);
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            openings_family_btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(GamesAction::SetOpeningsByFamily(true));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            openings_exact_btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(GamesAction::SetOpeningsByFamily(false));
                }
            });
        }
        op_mode_grp.append(&openings_family_btn);
        op_mode_grp.append(&openings_exact_btn);
        op_bar.append(&op_mode_grp);

        op_bar.append(
            &gtk::Label::builder()
                .label("Min games")
                .margin_start(6)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let openings_min_spin = gtk::SpinButton::with_range(1.0, 100.0, 1.0);
        openings_min_spin.set_value(initial.openings_min_games as f64);
        openings_min_spin.set_width_chars(3);
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            openings_min_spin.connect_value_changed(move |sp| {
                if !guard.get() {
                    cb(GamesAction::SetOpeningsMinGames(
                        sp.value().round().max(1.0) as u64,
                    ));
                }
            });
        }
        op_bar.append(&openings_min_spin);
        op_bar.append(&gtk::Box::builder().hexpand(true).build());

        let sort_grp = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        sort_grp.append(
            &gtk::Label::builder()
                .label("Sort:")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let make_sort = |key: OpeningSort| {
            let btn = gtk::Button::builder()
                .label(key.title())
                .css_classes(["flat", "caption"])
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            btn.connect_clicked(move |_| cb(GamesAction::SetOpeningsSort(key)));
            btn
        };
        let os_games = make_sort(OpeningSort::Games);
        let os_score = make_sort(OpeningSort::Score);
        let os_acc = make_sort(OpeningSort::Accuracy);
        let os_name = make_sort(OpeningSort::Name);
        for b in [&os_games, &os_score, &os_acc, &os_name] {
            sort_grp.append(b);
        }
        op_bar.append(&sort_grp);
        openings_page.append(&op_bar);
        openings_page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let openings_rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_start(12)
            .margin_end(12)
            .margin_top(4)
            .margin_bottom(12)
            .build();
        let openings_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&openings_rows_box)
            .build();
        openings_page.append(&openings_scroll);
        tab_stack.add_named(&openings_page, Some(GamesTab::Openings.id()));

        // ── Page 4: Repertoire Insights ──────────────────────────────────────
        let insights_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let ins_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let ins_grp = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let insights_family_btn = gtk::ToggleButton::builder()
            .label("By family")
            .can_focus(false)
            .build();
        let insights_line_btn = gtk::ToggleButton::builder()
            .label("By exact line")
            .can_focus(false)
            .build();
        insights_line_btn.set_group(Some(&insights_family_btn));
        syncing_ui.set(true);
        insights_family_btn.set_active(true);
        syncing_ui.set(false);
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            insights_family_btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(GamesAction::SetInsightsByLine(false));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            insights_line_btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(GamesAction::SetInsightsByLine(true));
                }
            });
        }
        ins_grp.append(&insights_family_btn);
        ins_grp.append(&insights_line_btn);
        ins_bar.append(&ins_grp);
        ins_bar.append(&gtk::Box::builder().hexpand(true).build());
        ins_bar.append(&info_popover_button(
            "Opening verdicts evaluate middlegame exit positions across up to 200 recent games using a 95% Wilson lower bound:\n\
             • Consistent strength: ≥ 10 eligible games and lower bound ≥ 50%\n\
             • Promising opening: 5–9 eligible games (or lower bound < 50%) with ≥ 70% equal/ahead exits\n\
             • Worth reviewing: ≥ 5 eligible games below threshold\n\
             • More games needed: fewer than 5 eligible middlegame exits\n\n\
             Recurring mistakes group transposition-matched blunders and mistakes across ≥ 2 distinct games.",
        ));
        insights_page.append(&ins_bar);

        let insights_body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_bottom(12)
            .build();
        let insights_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&insights_body_box)
            .build();
        insights_page.append(&insights_scroll);
        tab_stack.add_named(&insights_page, Some(GamesTab::Insights.id()));

        // ── Page 5: Scout Reports ────────────────────────────────────────────
        let scout_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let scout_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let scout_ids = Rc::new(RefCell::new(Vec::<i64>::new()));
        let scout_dropdown = gtk::DropDown::from_strings(&["No saved scout reports"]);
        scout_dropdown.set_hexpand(true);
        scout_dropdown.set_sensitive(false);
        {
            let ids = Rc::clone(&scout_ids);
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            scout_dropdown.connect_selected_notify(move |dd| {
                if guard.get() {
                    return;
                }
                let picked = ids.borrow().get(dd.selected() as usize).copied();
                if let Some(id) = picked {
                    let cb = Rc::clone(&cb);
                    gtk::glib::idle_add_local_once(move || {
                        cb(GamesAction::SelectScoutReport(id));
                    });
                }
            });
        }
        let scout_analyze_btn = gtk::Button::builder()
            .label("Analyze snapshot")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            scout_analyze_btn.connect_clicked(move |_| cb(GamesAction::AnalyzeActiveScout));
        }
        let scout_new_btn = gtk::Button::builder()
            .label("New scout report")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            scout_new_btn.connect_clicked(move |_| cb(GamesAction::CreateScoutReport));
        }
        scout_bar.append(&scout_dropdown);
        scout_bar.append(&scout_analyze_btn);
        scout_bar.append(&scout_new_btn);
        scout_page.append(&scout_bar);

        let scout_body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_bottom(12)
            .build();
        let scout_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&scout_body_box)
            .build();
        scout_page.append(&scout_scroll);
        tab_stack.add_named(&scout_page, Some(GamesTab::Scout.id()));

        root.append(&tab_stack);

        Self {
            root,
            top_row,
            filter_row,
            tab_buttons: [
                (GamesTab::Games, b_games),
                (GamesTab::Overview, b_overview),
                (GamesTab::Openings, b_openings),
                (GamesTab::Insights, b_insights),
                (GamesTab::Scout, b_scout),
            ],
            tab_stack,
            sync_btn,
            masters_btn,
            accounts_btn,
            db_dropdown,
            db_names,
            db_labels: RefCell::new(vec!["No database".into()]),
            speed_btn,
            speed_checks,
            speed_clear_btn,
            side_dropdown,
            search_entry,
            filters_btn,
            chips_box,
            adv_result,
            adv_rated,
            adv_eco_from,
            adv_eco_to,
            adv_date_from,
            adv_date_to,
            adv_min_elo,
            adv_max_elo,
            adv_min_moves,
            adv_max_moves,
            adv_event,
            adv_variations,
            list_summary_lbl,
            batch_btn,
            clear_sel_btn,
            prev_btn,
            next_btn,
            games_hdr_speed,
            games_hdr_moves,
            games_hdr_eco,
            games_row_secondary: RefCell::new(Vec::new()),
            is_narrow: Cell::new(false),
            games_rows_box,
            games_scroller,
            overview_date_bar,
            date_preset_buttons,
            overview_date_from,
            overview_date_to,
            trend_chart,
            chart_mode_buttons: [
                (OverviewChartMode::Rating, cm_rating),
                (OverviewChartMode::Accuracy, cm_acc),
                (OverviewChartMode::Activity, cm_act),
            ],
            breakdown_dropdown,
            overview_kpi_flow,
            overview_chart_card,
            overview_breakdown_box,
            overview_notice_box,
            openings_family_btn,
            openings_exact_btn,
            openings_min_spin,
            openings_sort_buttons: [
                (OpeningSort::Games, os_games),
                (OpeningSort::Score, os_score),
                (OpeningSort::Accuracy, os_acc),
                (OpeningSort::Name, os_name),
            ],
            openings_rows_box,
            insights_family_btn,
            insights_line_btn,
            insights_body_box,
            scout_dropdown,
            scout_ids,
            scout_labels: RefCell::new(vec!["No saved scout reports".into()]),
            scout_new_btn,
            scout_analyze_btn,
            scout_body_box,
            dirty_list: Cell::new(true),
            dirty_overview: Cell::new(true),
            dirty_openings: Cell::new(true),
            dirty_insights: Cell::new(true),
            dirty_scout: Cell::new(true),
            syncing_ui,
            on_action,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn focus_search(&self) {
        self.search_entry.grab_focus();
    }

    pub fn open_speed_popover(&self) {
        self.speed_btn.popup();
    }

    pub fn disable_transitions_for_capture(&self) {
        self.tab_stack
            .set_transition_type(gtk::StackTransitionType::None);
    }

    pub fn set_narrow(&self, narrow: bool) {
        self.is_narrow.set(narrow);
        let show_secondary = !narrow;
        self.games_hdr_speed.set_visible(show_secondary);
        self.games_hdr_moves.set_visible(show_secondary);
        self.games_hdr_eco.set_visible(show_secondary);
        for lbl in self.games_row_secondary.borrow().iter() {
            lbl.set_visible(show_secondary);
        }
        if narrow {
            self.root.set_margin_start(10);
            self.root.set_margin_end(10);
            self.top_row.set_orientation(gtk::Orientation::Vertical);
            self.filter_row.set_orientation(gtk::Orientation::Vertical);
            self.overview_date_bar
                .set_orientation(gtk::Orientation::Vertical);
            self.overview_kpi_flow.set_max_children_per_line(2);
        } else {
            self.root.set_margin_start(16);
            self.root.set_margin_end(16);
            self.top_row.set_orientation(gtk::Orientation::Horizontal);
            self.filter_row
                .set_orientation(gtk::Orientation::Horizontal);
            self.overview_date_bar
                .set_orientation(gtk::Orientation::Horizontal);
            self.overview_kpi_flow.set_max_children_per_line(4);
        }
    }

    pub fn sync(
        &self,
        st: &GamesState,
        palette: &OmarchyPalette,
        has_engine: bool,
        job_busy: bool,
        scout_progress: Option<(u64, u64)>,
        flags: GamesSyncFlags,
    ) {
        self.syncing_ui.set(true);

        if flags.list {
            self.dirty_list.set(true);
        }
        if flags.overview {
            self.dirty_overview.set(true);
        }
        if flags.openings {
            self.dirty_openings.set(true);
        }
        if flags.insights {
            self.dirty_insights.set(true);
        }
        if flags.scout {
            self.dirty_scout.set(true);
        }

        // Top actions
        let active_acct = st.active_account();
        self.sync_btn.set_visible(active_acct.is_some());
        self.sync_btn.set_sensitive(!job_busy);
        self.masters_btn.set_sensitive(!job_busy);
        if let Some(a) = active_acct {
            self.sync_btn
                .set_tooltip_text(Some(&format!("Sync Chess.com · {}", a.username)));
            self.accounts_btn.set_label("Accounts");
        } else if st.accounts.is_empty() {
            self.accounts_btn.set_label("Connect Chess.com");
        } else {
            self.accounts_btn.set_label("Accounts");
        }

        // Sub-tab toggles
        self.tab_stack.set_visible_child_name(st.active_tab.id());
        for (tab, btn) in &self.tab_buttons {
            if *tab == st.active_tab {
                btn.set_active(true);
            }
        }

        if flags.filters {
            self.sync_filter_controls(st);
        }

        match st.active_tab {
            GamesTab::Games => {
                if self.dirty_list.replace(false) {
                    self.render_games_list(st, has_engine, job_busy);
                }
            }
            GamesTab::Overview => {
                let active_preset = DateRangePreset::detect(
                    &st.filters.date_from,
                    &st.filters.date_to,
                    chess_core::chesscom::now(),
                );
                for (preset, btn) in &self.date_preset_buttons {
                    btn.set_active(active_preset == Some(*preset));
                }
                if !self.overview_date_from.has_focus()
                    && self.overview_date_from.text().as_str() != st.filters.date_from
                {
                    self.overview_date_from.set_text(&st.filters.date_from);
                }
                if !self.overview_date_to.has_focus()
                    && self.overview_date_to.text().as_str() != st.filters.date_to
                {
                    self.overview_date_to.set_text(&st.filters.date_to);
                }
                for (mode, btn) in &self.chart_mode_buttons {
                    if *mode == st.chart_mode {
                        btn.set_active(true);
                    }
                }
                if let Some(pos) = BreakdownKind::ALL.iter().position(|k| *k == st.breakdown) {
                    self.breakdown_dropdown.set_selected(pos as u32);
                }
                if self.dirty_overview.replace(false) {
                    self.render_overview(st, palette);
                }
            }
            GamesTab::Openings => {
                self.openings_family_btn.set_active(st.openings_by_family);
                self.openings_exact_btn.set_active(!st.openings_by_family);
                if self.openings_min_spin.value().round() as u64 != st.openings_min_games {
                    self.openings_min_spin
                        .set_value(st.openings_min_games as f64);
                }
                for (key, btn) in &self.openings_sort_buttons {
                    if *key == st.openings_sort {
                        let arrow = if st.openings_desc { " ↓" } else { " ↑" };
                        btn.set_label(&format!("{}{arrow}", key.title()));
                        btn.add_css_class("accent");
                    } else {
                        btn.set_label(key.title());
                        btn.remove_css_class("accent");
                    }
                }
                if self.dirty_openings.replace(false) {
                    self.render_openings(st, palette);
                }
            }
            GamesTab::Insights => {
                self.insights_family_btn.set_active(!st.insights_by_line);
                self.insights_line_btn.set_active(st.insights_by_line);
                if self.dirty_insights.replace(false) {
                    self.render_insights(st, palette, has_engine, job_busy);
                }
            }
            GamesTab::Scout => {
                self.scout_new_btn
                    .set_sensitive(active_acct.is_some() && !job_busy);
                if self.dirty_scout.replace(false) {
                    self.render_scout(st, palette, has_engine, job_busy, scout_progress);
                }
            }
        }

        self.syncing_ui.set(false);
    }

    fn sync_filter_controls(&self, st: &GamesState) {
        let (labels, idx) = {
            let mut names = self.db_names.borrow_mut();
            names.clear();
            let labels: Vec<String> = if st.databases.is_empty() {
                vec!["No database".into()]
            } else {
                st.databases
                    .iter()
                    .map(|(n, count)| {
                        names.push(n.clone());
                        format!("{n} ({count})")
                    })
                    .collect()
            };
            let idx = st
                .filters
                .database
                .as_deref()
                .and_then(|cur| names.iter().position(|n| n == cur))
                .unwrap_or(0) as u32;
            (labels, idx)
        };
        if *self.db_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.db_dropdown
                .set_model(Some(&gtk::StringList::new(&refs)));
            *self.db_labels.borrow_mut() = labels;
        }
        if self.db_dropdown.selected() != idx {
            self.db_dropdown.set_selected(idx);
        }
        self.db_dropdown.set_sensitive(!st.databases.is_empty());

        let speed_label = st.filters.speeds_button_label();
        if self.speed_btn.label().as_deref() != Some(speed_label.as_str()) {
            self.speed_btn.set_label(&speed_label);
        }
        self.speed_btn
            .set_tooltip_text(Some(&st.filters.speeds_tooltip()));
        for (key, chk) in &self.speed_checks {
            let want = st.filters.has_speed(key);
            if chk.is_active() != want {
                chk.set_active(want);
            }
        }
        self.speed_clear_btn
            .set_sensitive(!st.filters.time_categories.is_empty());

        let side_idx = SIDE_OPTIONS
            .iter()
            .position(|(_, v)| *v == st.filters.side.as_deref())
            .unwrap_or(0) as u32;
        if self.side_dropdown.selected() != side_idx {
            self.side_dropdown.set_selected(side_idx);
        }

        if self.search_entry.text().as_str() != st.filters.search_query {
            self.search_entry.set_text(&st.filters.search_query);
        }

        // Sync advanced popover fields
        let res_idx = RESULT_OPTIONS
            .iter()
            .position(|(_, v)| *v == st.filters.result.as_deref())
            .unwrap_or(0) as u32;
        self.adv_result.set_selected(res_idx);
        let rated_idx = RATED_OPTIONS
            .iter()
            .position(|(_, v)| *v == st.filters.rated)
            .unwrap_or(0) as u32;
        self.adv_rated.set_selected(rated_idx);
        self.adv_eco_from.set_text(&st.filters.eco_from);
        self.adv_eco_to.set_text(&st.filters.eco_to);
        self.adv_date_from.set_text(&st.filters.date_from);
        self.adv_date_to.set_text(&st.filters.date_to);
        self.adv_min_elo.set_text(
            &st.filters
                .min_elo
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
        self.adv_max_elo.set_text(
            &st.filters
                .max_elo
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
        self.adv_min_moves.set_text(
            &st.filters
                .min_moves
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
        self.adv_max_moves.set_text(
            &st.filters
                .max_moves
                .map(|n| n.to_string())
                .unwrap_or_default(),
        );
        self.adv_event.set_text(&st.filters.event);
        self.adv_variations.set_active(st.filters.variations);

        let adv_n = st.filters.advanced_count();
        self.filters_btn.set_label(&if adv_n > 0 {
            format!("Filters ({adv_n})")
        } else {
            "Filters".into()
        });

        // Chips bar
        clear_flowbox(&self.chips_box);
        let chips = st.filters.active_chips();
        if chips.is_empty() {
            self.chips_box.set_visible(false);
        } else {
            for chip in chips {
                let btn = gtk::Button::builder()
                    .label(format!("{} ×", chip.label))
                    .can_focus(false)
                    .css_classes(["flat", "chess-chip"])
                    .tooltip_text("Click to remove filter")
                    .build();
                let key = chip.key;
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(GamesAction::RemoveChip(key.clone())));
                self.chips_box.insert(&btn, -1);
            }
            let clear = gtk::Button::builder()
                .label("Clear all")
                .can_focus(false)
                .css_classes(["flat", "caption"])
                .build();
            let cb = Rc::clone(&self.on_action);
            clear.connect_clicked(move |_| cb(GamesAction::ClearAllFilters));
            self.chips_box.insert(&clear, -1);
            self.chips_box.set_visible(true);
        }
    }

    fn render_games_list(&self, st: &GamesState, has_engine: bool, job_busy: bool) {
        clear_box(&self.games_rows_box);
        self.games_row_secondary.borrow_mut().clear();

        let sel_count = st.selected_ids.len();
        self.batch_btn.set_visible(sel_count > 0);
        self.clear_sel_btn.set_visible(sel_count > 0);
        self.batch_btn.set_sensitive(has_engine && !job_busy);
        self.batch_btn
            .set_label(&format!("Review selected ({sel_count}/{MAX_BATCH_SELECT})"));
        self.batch_btn.set_tooltip_text(Some(if has_engine {
            "Run Stockfish review on selected games"
        } else {
            "Configure Stockfish in Preferences to run game reviews"
        }));

        if st.databases.is_empty() {
            self.list_summary_lbl.set_label("No databases yet");
            self.prev_btn.set_sensitive(false);
            self.next_btn.set_sensitive(false);
            self.games_rows_box.append(&self.empty_library_card());
            return;
        }

        if let Some(ref err) = st.search_error {
            self.list_summary_lbl.set_label("Search error");
            self.prev_btn.set_sensitive(false);
            self.next_btn.set_sensitive(false);
            self.games_rows_box.append(
                &gtk::Label::builder()
                    .label(err)
                    .wrap(true)
                    .margin_top(24)
                    .css_classes(["dim-label"])
                    .build(),
            );
            return;
        }

        let Some(ref res) = st.search_result else {
            self.list_summary_lbl.set_label("Loading games…");
            self.prev_btn.set_sensitive(false);
            self.next_btn.set_sensitive(false);
            return;
        };

        let start = if res.games.is_empty() {
            0
        } else {
            st.page_offset as u64 + 1
        };
        let end = st.page_offset as u64 + res.games.len() as u64;
        let o = &res.outcomes;
        let unfinished = if o.unfinished > 0 {
            format!(" · * {}", o.unfinished)
        } else {
            String::new()
        };
        self.list_summary_lbl.set_label(&format!(
            "{start}–{end} of {} games · W {} · D {} · B {}{unfinished} ({:.0} ms)",
            res.total, o.white, o.draws, o.black, res.elapsed_ms
        ));
        self.prev_btn.set_sensitive(st.page_offset > 0);
        self.next_btn.set_sensitive(end < res.total);

        if res.games.is_empty() {
            let empty = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .halign(gtk::Align::Center)
                .margin_top(42)
                .margin_bottom(42)
                .build();
            empty.append(
                &gtk::Label::builder()
                    .label("No matching games")
                    .css_classes(["title-4"])
                    .build(),
            );
            empty.append(
                &gtk::Label::builder()
                    .label("Adjust or clear your active filters, or import a PGN file.")
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
            if !st.filters.active_chips().is_empty() {
                let btn = gtk::Button::builder()
                    .label("Clear filters")
                    .halign(gtk::Align::Center)
                    .margin_top(4)
                    .build();
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(GamesAction::ClearAllFilters));
                empty.append(&btn);
            }
            self.games_rows_box.append(&empty);
            return;
        }

        let active_acct = st.active_account();
        for g in &res.games {
            let selected = st.selected_ids.contains(&g.id);
            let row = self.build_game_row(g, active_acct, selected, has_engine, job_busy);
            self.games_rows_box.append(&row);
        }
        self.games_scroller.vadjustment().set_value(0.0);
    }

    fn build_game_row(
        &self,
        g: &GameSummary,
        active_acct: Option<&ChesscomAccount>,
        selected: bool,
        has_engine: bool,
        job_busy: bool,
    ) -> gtk::Box {
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["chess-games-row"])
            .build();

        let check = gtk::CheckButton::builder()
            .active(selected)
            .valign(gtk::Align::Center)
            .tooltip_text("Select for batch Stockfish review (up to 10)")
            .build();
        {
            let gid = g.id;
            let cb = Rc::clone(&self.on_action);
            check.connect_toggled(move |_| cb(GamesAction::ToggleSelect(gid)));
        }
        outer.append(&check);

        // Single-click main button opens directly in Study (Review tab if analyzed, else Moves).
        let open_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .hexpand(true)
            .build();

        let badge_slot = gtk::Box::builder()
            .width_request(24)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let badge = gtk::Label::builder()
            .label(if g.reviewed { "✓" } else { "·" })
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_request(20)
            .css_classes(if g.reviewed {
                vec!["caption", "chess-reviewed-badge"]
            } else {
                vec!["caption", "dim-label"]
            })
            .tooltip_text(if g.reviewed {
                "Reviewed with Stockfish"
            } else {
                "Not yet reviewed"
            })
            .build();
        badge_slot.append(&badge);
        open_inner.append(&badge_slot);

        let user_side = user_side_in_game(g, active_acct);
        let title_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        let matchup = format_matchup(g, user_side);
        let players_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        if let Some(side) = user_side {
            let dot_cls = match side {
                UserSide::White => "white",
                UserSide::Black => "black",
            };
            players_row.append(
                &gtk::Box::builder()
                    .valign(gtk::Align::Center)
                    .css_classes(["chess-side-dot", "chess-games-dot", dot_cls])
                    .build(),
            );
        }
        let players_lbl = gtk::Label::builder()
            .label(matchup)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        players_row.append(&players_lbl);
        title_col.append(&players_row);
        let has_event = !g.event.is_empty() && g.event != "?" && g.event != "Live Chess";
        let has_opening = !g.opening.is_empty();
        let subtitle = match (has_opening, has_event) {
            (true, true) => Some(format!("{} · {}", g.opening, g.event)),
            (true, false) => Some(g.opening.clone()),
            (false, true) => Some(g.event.clone()),
            (false, false) => None,
        };
        if let Some(sub) = subtitle {
            title_col.append(
                &gtk::Label::builder()
                    .label(sub)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
        }
        open_inner.append(&title_col);

        let show_secondary = !self.is_narrow.get();
        let speed_txt = if g.time_category == "unknown" || g.time_category.is_empty() {
            "—".into()
        } else {
            title_case(&g.time_category)
        };
        let speed_lbl = gtk::Label::builder()
            .label(speed_txt)
            .xalign(0.0)
            .width_request(74)
            .visible(show_secondary)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        open_inner.append(&speed_lbl);

        let res_pretty = match g.result.as_str() {
            "1/2-1/2" => "½-½",
            other => other,
        };
        let (res_label, res_classes, res_tip): (&str, Vec<&str>, Option<String>) =
            if let Some(side) = user_side {
                let side_name = match side {
                    UserSide::White => "White",
                    UserSide::Black => "Black",
                };
                match user_outcome(side, &g.result) {
                    UserOutcome::Win => (
                        "Win",
                        vec!["caption", "chess-pill", "chess-result-pill", "win"],
                        Some(format!("Won as {side_name} ({res_pretty})")),
                    ),
                    UserOutcome::Loss => (
                        "Loss",
                        vec!["caption", "chess-pill", "chess-result-pill", "loss"],
                        Some(format!("Lost as {side_name} ({res_pretty})")),
                    ),
                    UserOutcome::Draw => (
                        "Draw",
                        vec!["caption", "chess-pill", "chess-result-pill", "draw"],
                        Some(format!("Drew as {side_name} ({res_pretty})")),
                    ),
                    UserOutcome::Unfinished => (
                        res_pretty,
                        vec!["caption", "tabular-nums", "chess-pill"],
                        None,
                    ),
                }
            } else {
                (
                    res_pretty,
                    vec!["caption", "tabular-nums", "chess-pill"],
                    None,
                )
            };
        let res_pill = gtk::Label::builder()
            .label(res_label)
            .xalign(0.5)
            .width_request(62)
            .css_classes(res_classes)
            .valign(gtk::Align::Center)
            .build();
        if let Some(tip) = res_tip {
            res_pill.set_tooltip_text(Some(&tip));
        }
        open_inner.append(&res_pill);

        let moves_n = g.plies.div_ceil(2);
        let moves_lbl = gtk::Label::builder()
            .label(format!("{moves_n}"))
            .xalign(1.0)
            .width_request(48)
            .visible(show_secondary)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        open_inner.append(&moves_lbl);

        let eco_lbl = gtk::Label::builder()
            .label(if g.eco.is_empty() {
                "—"
            } else {
                g.eco.as_str()
            })
            .xalign(0.5)
            .width_request(42)
            .visible(show_secondary)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        if !g.opening.is_empty() {
            eco_lbl.set_tooltip_text(Some(&g.opening));
        }
        open_inner.append(&eco_lbl);
        {
            let mut sec = self.games_row_secondary.borrow_mut();
            sec.push(speed_lbl);
            sec.push(moves_lbl);
            sec.push(eco_lbl);
        }

        let clean_date = g.date.replace(".??", "").replace('.', "-");
        open_inner.append(
            &gtk::Label::builder()
                .label(if clean_date.is_empty() || clean_date == "????" {
                    "—"
                } else {
                    clean_date.as_str()
                })
                .xalign(1.0)
                .width_request(84)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );

        let open_btn = gtk::Button::builder()
            .child(&open_inner)
            .hexpand(true)
            .can_focus(false)
            .css_classes(["flat", "chess-row-btn"])
            .build();
        {
            let gid = g.id;
            let reviewed = g.reviewed;
            let cb = Rc::clone(&self.on_action);
            open_btn.connect_clicked(move |_| {
                cb(GamesAction::OpenGame {
                    game_id: gid,
                    node: 0,
                    open_review: reviewed,
                });
            });
        }
        outer.append(&open_btn);

        // [•••] secondary row menu
        let menu_pop = gtk::Popover::new();
        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(4)
            .margin_end(4)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        let add_item = |label: &str, sensitive: bool, destructive: bool, action: GamesAction| {
            let mut classes = vec!["flat"];
            if destructive {
                classes.push("destructive-action");
            }
            let item = gtk::Button::builder()
                .label(label)
                .sensitive(sensitive)
                .css_classes(classes)
                .build();
            if let Some(child) = item.child().and_then(|w| w.downcast::<gtk::Label>().ok()) {
                child.set_xalign(0.0);
            }
            let cb = Rc::clone(&self.on_action);
            let pop = menu_pop.clone();
            item.connect_clicked(move |_| {
                pop.popdown();
                cb(action.clone());
            });
            menu_box.append(&item);
        };
        add_item(
            "Open in Study (Moves)",
            true,
            false,
            GamesAction::OpenGame {
                game_id: g.id,
                node: 0,
                open_review: false,
            },
        );
        if g.reviewed {
            add_item(
                "Open saved Review",
                true,
                false,
                GamesAction::OpenGame {
                    game_id: g.id,
                    node: 0,
                    open_review: true,
                },
            );
        }
        add_item(
            if g.reviewed {
                "Re-run Stockfish review"
            } else {
                "Review with Stockfish"
            },
            has_engine && !job_busy,
            false,
            GamesAction::ReviewGame(g.id),
        );
        add_item("Copy PGN", true, false, GamesAction::CopyGamePgn(g.id));
        menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        add_item(
            "Delete game…",
            !job_busy,
            true,
            GamesAction::DeleteGame(g.id),
        );
        menu_pop.set_child(Some(&menu_box));

        let more_btn = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .popover(&menu_pop)
            .valign(gtk::Align::Center)
            .can_focus(false)
            .css_classes(["flat"])
            .tooltip_text("Game actions")
            .build();
        outer.append(&more_btn);

        outer
    }

    fn render_overview(&self, st: &GamesState, palette: &OmarchyPalette) {
        clear_flowbox(&self.overview_kpi_flow);
        clear_box(&self.overview_breakdown_box);
        clear_box(&self.overview_notice_box);

        let Some(acct) = st.active_account() else {
            // Plain PGN reference database — still show clean collection outcome KPIs + account CTA.
            self.overview_chart_card.set_visible(false);
            if let Some(ref res) = st.search_result {
                let o = &res.outcomes;
                let tot = res.total.max(o.total());
                self.overview_kpi_flow.insert(
                    &kpi_card("GAMES", &tot.to_string(), "Matching database filter", None),
                    -1,
                );
                let w_pct = if tot > 0 {
                    o.white as f64 * 100.0 / tot as f64
                } else {
                    0.0
                };
                let d_pct = if tot > 0 {
                    o.draws as f64 * 100.0 / tot as f64
                } else {
                    0.0
                };
                let b_pct = if tot > 0 {
                    o.black as f64 * 100.0 / tot as f64
                } else {
                    0.0
                };
                let bar = wdl_bar_widget(o.white, o.draws, o.black, o.unfinished, 140, 10, palette);
                self.overview_kpi_flow.insert(
                    &kpi_card(
                        "WHITE WINS",
                        &format!("{w_pct:.1}%"),
                        &format!("{} games", o.white),
                        Some(bar.upcast()),
                    ),
                    -1,
                );
                self.overview_kpi_flow.insert(
                    &kpi_card(
                        "DRAWS",
                        &format!("{d_pct:.1}%"),
                        &format!("{} games", o.draws),
                        None,
                    ),
                    -1,
                );
                self.overview_kpi_flow.insert(
                    &kpi_card(
                        "BLACK WINS",
                        &format!("{b_pct:.1}%"),
                        &format!("{} games", o.black),
                        None,
                    ),
                    -1,
                );
            }
            self.overview_notice_box.set_visible(true);
            self.overview_notice_box.append(&self.account_required_card(
                st,
                "Personal rating, accuracy & trend charts",
                "Connect a public Chess.com profile (or switch to a synced Chess.com database) to view monthly rating trends, accuracy, opponent breakdowns, Repertoire Insights, and Scout reports.",
            ));
            self.overview_breakdown_box.append(
                &gtk::Label::builder()
                    .label("Select a Chess.com database to inspect time, colour, termination, and weekday breakdowns.")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        };

        self.overview_notice_box.set_visible(false);
        self.overview_chart_card.set_visible(true);

        if let Some(ref err) = st.stats_error {
            self.overview_notice_box.set_visible(true);
            self.overview_notice_box.append(
                &gtk::Label::builder()
                    .label(err)
                    .wrap(true)
                    .css_classes(["dim-label"])
                    .build(),
            );
            return;
        }
        let Some(ref stats) = st.stats_json else {
            self.overview_breakdown_box.append(
                &gtk::Label::builder()
                    .label(format!("Computing analytics for {}…", acct.username))
                    .xalign(0.0)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        };

        let (kpi, series, rows) = parse_overview_stats(stats, st.chart_mode, st.breakdown);

        // 4 Headline KPI cards
        let games_sub = match (kpi.avg_moves, kpi.longest_win_streak) {
            (Some(m), s) if s > 1 => format!("Avg {m:.0} moves · best streak {s}"),
            (Some(m), _) => format!("Avg {m:.0} moves per game"),
            (None, _) => format!("Account: {}", acct.username),
        };
        self.overview_kpi_flow.insert(
            &kpi_card("GAMES", &kpi.games.to_string(), &games_sub, None),
            -1,
        );

        let bar = wdl_bar_widget(kpi.wins, kpi.draws, kpi.losses, 0, 150, 10, palette);
        self.overview_kpi_flow.insert(
            &kpi_card(
                "SCORE",
                &format!("{:.1}%", kpi.score_pct),
                &format!("W {} · D {} · L {}", kpi.wins, kpi.draws, kpi.losses),
                Some(bar.upcast()),
            ),
            -1,
        );

        let rating_val = kpi
            .latest_rating
            .map(|r| r.to_string())
            .unwrap_or_else(|| "—".into());
        let rating_sub = match (kpi.rating_delta, kpi.avg_opponent) {
            (Some(d), Some(opp)) => format!("{d:+} in span · avg opp {opp:.0}"),
            (Some(d), None) => format!("{d:+} across filtered span"),
            (None, Some(opp)) => format!("Avg opponent {opp:.0}"),
            (None, None) => "No rated games in span".into(),
        };
        self.overview_kpi_flow
            .insert(&kpi_card("RATING", &rating_val, &rating_sub, None), -1);

        let (acc_title, acc_val, acc_sub) = match (kpi.avg_accuracy, kpi.mean_cp_loss) {
            (Some(a), Some(cp)) => (
                "ACCURACY",
                format!("{a:.1}%"),
                format!("{cp:.0} avg cp loss ({} reviewed)", kpi.analyzed_games),
            ),
            (Some(a), None) => (
                "ACCURACY",
                format!("{a:.1}%"),
                format!("{} engine-reviewed locally", kpi.analyzed_games),
            ),
            (None, Some(cp)) => (
                "AVG CP LOSS",
                format!("{cp:.0}"),
                format!("Across {} reviewed games", kpi.analyzed_games),
            ),
            (None, None) => (
                "ACCURACY",
                "—".into(),
                "Run local reviews to measure".into(),
            ),
        };
        self.overview_kpi_flow
            .insert(&kpi_card(acc_title, &acc_val, &acc_sub, None), -1);

        // Trend chart
        self.trend_chart.update(series, st.chart_mode, palette);

        // Single breakdown table
        if rows.is_empty() {
            self.overview_breakdown_box.append(
                &gtk::Label::builder()
                    .label("No games match the current filters.")
                    .xalign(0.0)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        }
        let clickable = matches!(
            st.breakdown,
            BreakdownKind::TimeClass | BreakdownKind::Color | BreakdownKind::Length
        );
        let hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_start(if clickable { 8 } else { 0 })
            .margin_end(if clickable { 8 } else { 0 })
            .build();
        hdr.append(&col_header("GROUP", true, 0.0, 0));
        hdr.append(&col_header("GAMES", false, 1.0, 56));
        hdr.append(&col_header("W / D / L", false, 0.5, 118));
        hdr.append(&col_header("SCORE", false, 1.0, 56));
        hdr.append(&col_header("ACC", false, 1.0, 54));
        self.overview_breakdown_box.append(&hdr);
        self.overview_breakdown_box
            .append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        for r in rows {
            let drilldown = r.drilldown(st.breakdown);
            let line = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .margin_top(if drilldown.is_some() { 0 } else { 2 })
                .margin_bottom(if drilldown.is_some() { 0 } else { 2 })
                .build();
            line.append(
                &gtk::Label::builder()
                    .label(&r.label)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            line.append(
                &gtk::Label::builder()
                    .label(r.games.to_string())
                    .xalign(1.0)
                    .width_request(56)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            let bar = wdl_bar_widget(r.wins, r.draws, r.losses, 0, 118, 11, palette);
            bar.set_tooltip_text(Some(&format!(
                "W {} · D {} · L {}",
                r.wins, r.draws, r.losses
            )));
            line.append(&bar);
            line.append(
                &gtk::Label::builder()
                    .label(format!("{:.0}%", r.score_pct()))
                    .xalign(1.0)
                    .width_request(56)
                    .css_classes(["caption", "tabular-nums"])
                    .build(),
            );
            line.append(
                &gtk::Label::builder()
                    .label(
                        r.accuracy
                            .map(|a| format!("{a:.1}%"))
                            .unwrap_or_else(|| "—".into()),
                    )
                    .xalign(1.0)
                    .width_request(54)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            if let Some(drill) = drilldown {
                let btn = gtk::Button::builder()
                    .child(&line)
                    .can_focus(false)
                    .tooltip_text(format!("Click to view your {} games", r.label))
                    .css_classes(["flat", "chess-row-btn"])
                    .build();
                let label = r.label.clone();
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| {
                    cb(GamesAction::FilterByBreakdown {
                        drilldown: drill.clone(),
                        label: label.clone(),
                    });
                });
                self.overview_breakdown_box.append(&btn);
            } else {
                self.overview_breakdown_box.append(&line);
            }
        }
    }

    fn render_openings(&self, st: &GamesState, palette: &OmarchyPalette) {
        clear_box(&self.openings_rows_box);

        if st.active_account().is_none() {
            self.openings_rows_box.append(&self.account_required_card(
                st,
                "Personal White & Black openings",
                "Connect a public Chess.com account (or select a synced Chess.com database) to group your openings by major family and compare White vs. Black win rates.",
            ));
            return;
        }
        let Some(ref stats) = st.stats_json else {
            self.openings_rows_box.append(
                &gtk::Label::builder()
                    .label("Loading openings…")
                    .xalign(0.0)
                    .margin_top(16)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        };

        let rows = parse_opening_rows(
            stats,
            st.openings_by_family,
            st.openings_min_games,
            st.openings_sort,
            st.openings_desc,
            &st.filters.search_query,
        );
        if rows.is_empty() {
            self.openings_rows_box.append(
                &gtk::Label::builder()
                    .label("No openings meet the current min-games and filter criteria.")
                    .halign(gtk::Align::Center)
                    .margin_top(32)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
            return;
        }

        let hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_start(8)
            .margin_end(8)
            .build();
        hdr.append(&col_header("SIDE", false, 0.0, 22));
        hdr.append(&col_header("OPENING", true, 0.0, 0));
        hdr.append(&col_header("GAMES", false, 1.0, 56));
        hdr.append(&col_header("W / D / L", false, 0.5, 118));
        hdr.append(&col_header("SCORE", false, 1.0, 56));
        hdr.append(&col_header("ACC", false, 1.0, 54));
        self.openings_rows_box.append(&hdr);
        self.openings_rows_box
            .append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        for r in rows.iter().take(150) {
            let line = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(10)
                .build();
            let dot = gtk::Box::builder()
                .valign(gtk::Align::Center)
                .halign(gtk::Align::Center)
                .css_classes([
                    "chess-side-dot",
                    if r.side == "black" { "black" } else { "white" },
                ])
                .tooltip_text(if r.side == "black" { "Black" } else { "White" })
                .build();
            let dot_wrap = gtk::Box::builder()
                .width_request(22)
                .halign(gtk::Align::Center)
                .valign(gtk::Align::Center)
                .build();
            dot_wrap.append(&dot);
            line.append(&dot_wrap);

            line.append(
                &gtk::Label::builder()
                    .label(&r.name)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            line.append(
                &gtk::Label::builder()
                    .label(r.games.to_string())
                    .xalign(1.0)
                    .width_request(56)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            let bar = wdl_bar_widget(r.wins, r.draws, r.losses, 0, 118, 11, palette);
            bar.set_tooltip_text(Some(&format!(
                "W {} · D {} · L {}",
                r.wins, r.draws, r.losses
            )));
            line.append(&bar);
            line.append(
                &gtk::Label::builder()
                    .label(format!("{:.0}%", r.score_pct))
                    .xalign(1.0)
                    .width_request(56)
                    .css_classes(["caption", "tabular-nums"])
                    .build(),
            );
            line.append(
                &gtk::Label::builder()
                    .label(
                        r.accuracy
                            .map(|a| format!("{a:.1}%"))
                            .unwrap_or_else(|| "—".into()),
                    )
                    .xalign(1.0)
                    .width_request(54)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            let tip = match (&r.eco_from, &r.eco_to) {
                (Some(a), Some(b)) if a == b => {
                    format!("Click to view your {} {a} games ({})", r.side, r.name)
                }
                (Some(a), Some(b)) => {
                    format!("Click to view your {} {a}–{b} games ({})", r.side, r.name)
                }
                _ => format!("Click to filter {} games", r.side),
            };
            let btn = gtk::Button::builder()
                .child(&line)
                .can_focus(false)
                .tooltip_text(tip)
                .css_classes(["flat", "chess-row-btn"])
                .build();
            let side = r.side.clone();
            let eco_from = r.eco_from.clone();
            let eco_to = r.eco_to.clone();
            let name = r.name.clone();
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| {
                cb(GamesAction::FilterByOpening {
                    side: side.clone(),
                    eco_from: eco_from.clone(),
                    eco_to: eco_to.clone(),
                    name: name.clone(),
                });
            });
            self.openings_rows_box.append(&btn);
        }
    }

    fn render_insights(
        &self,
        st: &GamesState,
        palette: &OmarchyPalette,
        has_engine: bool,
        job_busy: bool,
    ) {
        clear_box(&self.insights_body_box);

        if st.active_account().is_none() {
            self.insights_body_box.append(&self.account_required_card(
                st,
                "Repertoire Insights",
                "Connect a public Chess.com profile (or select a synced Chess.com database) to rank your opening middlegame exits with Wilson 95% confidence and spot recurring transposition mistakes.",
            ));
            return;
        }
        if let Some(ref err) = st.insights_error {
            self.insights_body_box.append(
                &gtk::Label::builder()
                    .label(err)
                    .wrap(true)
                    .css_classes(["dim-label"])
                    .build(),
            );
            return;
        }
        let Some(ref ins) = st.insights else {
            self.insights_body_box.append(
                &gtk::Label::builder()
                    .label("Computing Repertoire Insights…")
                    .xalign(0.0)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        };

        // Coverage strip
        let cov = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["chess-stat-card"])
            .build();
        let cov_text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        let excl = if ins.excluded > 0 {
            format!(" · {} stale excluded", ins.excluded)
        } else {
            String::new()
        };
        cov_text.append(
            &gtk::Label::builder()
                .label(format!(
                    "{} / {} recent games reviewed{excl}",
                    ins.reviewed, ins.sampled
                ))
                .xalign(0.0)
                .css_classes(["heading", "tabular-nums"])
                .build(),
        );
        cov_text.append(
            &gtk::Label::builder()
                .label(format!(
                    "Window covers latest {} of {} matching games (zero engine calls to compute).",
                    ins.sampled, ins.matching
                ))
                .xalign(0.0)
                .wrap(true)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        cov.append(&cov_text);

        let pending = ins.missing + ins.excluded;
        if pending > 0 {
            let n10 = pending.min(10);
            let btn10 = gtk::Button::builder()
                .label(format!("Review next {n10}"))
                .sensitive(has_engine && !job_busy)
                .valign(gtk::Align::Center)
                .css_classes(["suggested-action"])
                .build();
            {
                let cb = Rc::clone(&self.on_action);
                btn10.connect_clicked(move |_| cb(GamesAction::ReviewNextUnreviewed(n10)));
            }
            cov.append(&btn10);
            if pending > 10 {
                let n40 = pending.min(40);
                let btn40 = gtk::Button::builder()
                    .label(format!("Next {n40}"))
                    .sensitive(has_engine && !job_busy)
                    .valign(gtk::Align::Center)
                    .build();
                let cb = Rc::clone(&self.on_action);
                btn40.connect_clicked(move |_| cb(GamesAction::ReviewNextUnreviewed(n40)));
                cov.append(&btn40);
            }
        }
        self.insights_body_box.append(&cov);

        // 1. Opening Strength (Wilson 95% LB)
        let op_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-surface"])
            .build();
        let op_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        op_inner.append(
            &gtk::Label::builder()
                .label("Opening Strength (middlegame exit)")
                .xalign(0.0)
                .css_classes(["heading"])
                .build(),
        );
        if ins.openings.is_empty() {
            op_inner.append(
                &gtk::Label::builder()
                    .label("Review a few games with Stockfish to rank opening strength.")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
        } else {
            for o in ins.openings.iter().take(40) {
                op_inner.append(&self.build_insight_opening_row(o, palette));
            }
        }
        op_card.append(&op_inner);
        self.insights_body_box.append(&op_card);

        // 2. Recurring Mistakes (transposition-matched, >= 2 distinct games)
        let pat_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-surface"])
            .build();
        let pat_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        pat_inner.append(
            &gtk::Label::builder()
                .label("Recurring Mistakes (≥ 2 distinct games)")
                .xalign(0.0)
                .css_classes(["heading"])
                .build(),
        );
        if ins.patterns.is_empty() {
            pat_inner.append(
                &gtk::Label::builder()
                    .label("No repeated mistake patterns found across the reviewed sample yet.")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
        } else {
            for pat in ins.patterns.iter().take(20) {
                let block = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(5)
                    .css_classes(["chess-key-moment"])
                    .build();
                let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                top.append(
                    &gtk::Label::builder()
                        .label(&pat.title)
                        .xalign(0.0)
                        .hexpand(true)
                        .wrap(true)
                        .css_classes(["heading"])
                        .build(),
                );
                top.append(
                    &gtk::Label::builder()
                        .label(format!("{} games", pat.games.len()))
                        .css_classes(["caption", "tabular-nums", "chess-pill", "grade-mistake"])
                        .valign(gtk::Align::Center)
                        .build(),
                );
                block.append(&top);
                if !pat.advice.is_empty() {
                    block.append(
                        &gtk::Label::builder()
                            .label(&pat.advice)
                            .xalign(0.0)
                            .wrap(true)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                }
                let ex_flow = gtk::FlowBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .homogeneous(false)
                    .halign(gtk::Align::Start)
                    .row_spacing(4)
                    .column_spacing(6)
                    .max_children_per_line(6)
                    .margin_top(2)
                    .build();
                for ex in &pat.examples {
                    let text = if !ex.best.is_empty() {
                        format!(
                            "{} · {} (best {}) · {}",
                            ex.position, ex.played, ex.best, ex.title
                        )
                    } else {
                        format!("{} · {}", ex.position, ex.title)
                    };
                    let btn = gtk::Button::builder()
                        .label(text)
                        .can_focus(false)
                        .css_classes(["flat", "chess-example-pill", "tabular-nums"])
                        .tooltip_text(format!(
                            "Jump to Study → Review before ply {} ({})",
                            ex.ply, ex.loss
                        ))
                        .build();
                    let gid = ex.game;
                    let ply = ex.ply;
                    let before = ex.before;
                    let cb = Rc::clone(&self.on_action);
                    btn.connect_clicked(move |_| {
                        cb(GamesAction::OpenGameAtPly {
                            game_id: gid,
                            ply,
                            before,
                        });
                    });
                    ex_flow.insert(&btn, -1);
                }
                block.append(&ex_flow);
                pat_inner.append(&block);
            }
        }
        pat_card.append(&pat_inner);
        self.insights_body_box.append(&pat_card);
    }

    fn build_insight_opening_row(&self, o: &InsightOpening, palette: &OmarchyPalette) -> gtk::Box {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["chess-games-row"])
            .build();
        let dot = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes([
                "chess-side-dot",
                if o.side == "black" { "black" } else { "white" },
            ])
            .build();
        row.append(&dot);

        let info = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .build();
        info.append(
            &gtk::Label::builder()
                .label(format!("{} · {}", o.name, title_case(&o.speed)))
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        let lb_pct = o.confidence() * 100.0;
        info.append(
            &gtk::Label::builder()
                .label(format!(
                    "{} eligible ({} ahead · {} equal · {} worse) · Wilson 95% LB {lb_pct:.0}%",
                    o.eligible, o.ahead, o.equal, o.worse
                ))
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );
        row.append(&info);

        let bar = wdl_bar_widget(
            o.ahead as u64,
            o.equal as u64,
            o.worse as u64,
            0,
            88,
            10,
            palette,
        );
        row.append(&bar);

        row.append(
            &gtk::Label::builder()
                .label(o.rate())
                .xalign(1.0)
                .width_request(38)
                .css_classes(["caption", "tabular-nums"])
                .build(),
        );

        let verdict = o.verdict();
        let grade_cls = match verdict {
            "Consistent strength" => "grade-best",
            "Promising opening" => "grade-great",
            "Worth reviewing" => "grade-mistake",
            _ => "dim-label",
        };
        row.append(
            &gtk::Label::builder()
                .label(verdict)
                .css_classes(["caption", "chess-pill", grade_cls])
                .valign(gtk::Align::Center)
                .build(),
        );

        if let Some(ex) = o.examples.first() {
            let jump = gtk::Button::builder()
                .icon_name("go-next-symbolic")
                .css_classes(["flat"])
                .can_focus(false)
                .tooltip_text(format!("Inspect sample exit ({})", ex.title))
                .build();
            let gid = ex.game;
            let ply = ex.ply;
            let cb = Rc::clone(&self.on_action);
            jump.connect_clicked(move |_| {
                cb(GamesAction::OpenGameAtPly {
                    game_id: gid,
                    ply,
                    before: false,
                });
            });
            row.append(&jump);
        }
        row
    }

    fn render_scout(
        &self,
        st: &GamesState,
        palette: &OmarchyPalette,
        has_engine: bool,
        job_busy: bool,
        scout_progress: Option<(u64, u64)>,
    ) {
        clear_box(&self.scout_body_box);

        // Update saved snapshots dropdown
        let (labels, sel_idx) = {
            let mut ids = self.scout_ids.borrow_mut();
            ids.clear();
            if st.scout_reports.is_empty() {
                (vec!["No saved scout reports".into()], 0u32)
            } else {
                let labels: Vec<String> = st
                    .scout_reports
                    .iter()
                    .map(|r| {
                        ids.push(r.id);
                        r.dropdown_label()
                    })
                    .collect();
                let idx = st
                    .active_scout_id
                    .and_then(|aid| ids.iter().position(|x| *x == aid))
                    .unwrap_or(0) as u32;
                (labels, idx)
            }
        };
        if *self.scout_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.scout_dropdown
                .set_model(Some(&gtk::StringList::new(&refs)));
            *self.scout_labels.borrow_mut() = labels;
        }
        if self.scout_dropdown.selected() != sel_idx {
            self.scout_dropdown.set_selected(sel_idx);
        }
        self.scout_dropdown
            .set_sensitive(!st.scout_reports.is_empty());

        if st.active_account().is_none() {
            self.scout_analyze_btn.set_visible(false);
            self.scout_body_box.append(&self.account_required_card(
                st,
                "Latest-40 Scout Reports",
                "Connect a public Chess.com profile (or switch to a synced Chess.com database) to freeze a snapshot of your latest 40 games and uncover strengths, leaks, and time-trouble patterns.",
            ));
            return;
        }
        if let Some(ref err) = st.scout_error {
            self.scout_analyze_btn.set_visible(false);
            self.scout_body_box.append(
                &gtk::Label::builder()
                    .label(err)
                    .wrap(true)
                    .css_classes(["dim-label"])
                    .build(),
            );
            return;
        }
        let Some(ref report) = st.scout_report else {
            self.scout_analyze_btn.set_visible(false);
            let empty = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .halign(gtk::Align::Center)
                .margin_top(48)
                .build();
            empty.append(
                &gtk::Label::builder()
                    .label("No scout report selected")
                    .css_classes(["title-4"])
                    .build(),
            );
            empty.append(
                &gtk::Label::builder()
                    .label("Create a snapshot of your latest 40 matching games to track strengths and leaks over time.")
                    .wrap(true)
                    .justify(gtk::Justification::Center)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            self.scout_body_box.append(&empty);
            return;
        };

        let status = report["status"].as_str().unwrap_or("ready");
        let is_scouting_now = scout_progress.is_some();
        let needs_analysis = status != "complete";
        self.scout_analyze_btn.set_visible(needs_analysis);
        self.scout_analyze_btn
            .set_sensitive(has_engine && !job_busy);
        self.scout_analyze_btn.set_label(if is_scouting_now {
            "Analyzing…"
        } else {
            match status {
                "paused" | "partial" => "Resume Stockfish analysis",
                _ => "Analyze with Stockfish",
            }
        });
        if needs_analysis && !is_scouting_now {
            self.scout_analyze_btn.add_css_class("suggested-action");
            self.scout_new_btn.remove_css_class("suggested-action");
        } else {
            self.scout_analyze_btn.remove_css_class("suggested-action");
            self.scout_new_btn.add_css_class("suggested-action");
        }

        let sum = &report["summary"];
        let games = sum["games"].as_u64().unwrap_or(0);
        let wins = sum["wins"].as_u64().unwrap_or(0);
        let draws = sum["draws"].as_u64().unwrap_or(0);
        let losses = sum["losses"].as_u64().unwrap_or(0);
        let analyzed = sum["analyzed"].as_u64().unwrap_or(0);
        let created = report["created"].as_i64().unwrap_or(0);

        let status_label = if let Some((done, total)) = scout_progress {
            if total > 0 {
                format!("analyzing ({done}/{total})")
            } else {
                "starting Stockfish…".into()
            }
        } else {
            match status {
                "ready" => "awaiting Stockfish analysis".into(),
                "paused" | "partial" => "paused (partial)".into(),
                "complete" => "complete".into(),
                other => other.to_string(),
            }
        };

        // Header summary card
        let hdr_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .css_classes(["chess-stat-card"])
            .build();
        let left = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        let sc_pct = score_percent(wins, draws, games);
        left.append(
            &gtk::Label::builder()
                .label(format!(
                    "Snapshot {} · {games} games · {sc_pct:.1}% score",
                    format_unix_date(created)
                ))
                .xalign(0.0)
                .css_classes(["heading", "tabular-nums"])
                .build(),
        );
        left.append(
            &gtk::Label::builder()
                .label(format!(
                    "W {wins} · D {draws} · L {losses} · {analyzed}/{games} engine-reviewed · {status_label}"
                ))
                .xalign(0.0)
                .wrap(true)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );
        if let Some(err_msg) = report["error"].as_str() {
            left.append(
                &gtk::Label::builder()
                    .label(err_msg)
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "error"])
                    .build(),
            );
        }
        hdr_card.append(&left);
        hdr_card.append(&wdl_bar_widget(wins, draws, losses, 0, 130, 12, palette));
        self.scout_body_box.append(&hdr_card);

        // Live progress card while Stockfish analysis is running, or clear CTA when unanalyzed
        if let Some((done, total)) = scout_progress {
            let p_card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(8)
                .css_classes(["chess-stat-card"])
                .build();
            let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            top.append(
                &gtk::Label::builder()
                    .label(if total > 0 {
                        format!("Analyzing game {done} of {total} with Stockfish…")
                    } else {
                        "Starting Stockfish snapshot analysis…".into()
                    })
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["heading", "tabular-nums"])
                    .build(),
            );
            let stop_btn = gtk::Button::builder()
                .label("Stop")
                .css_classes(["destructive-action"])
                .build();
            {
                let cb = Rc::clone(&self.on_action);
                stop_btn.connect_clicked(move |_| cb(GamesAction::StopScoutAnalysis));
            }
            top.append(&stop_btn);
            p_card.append(&top);
            let bar = gtk::ProgressBar::new();
            if total > 0 {
                bar.set_fraction((done as f64 / total as f64).clamp(0.0, 1.0));
            } else {
                bar.set_fraction(0.03);
            }
            p_card.append(&bar);
            p_card.append(
                &gtk::Label::builder()
                    .label("Partial progress saves after every game — you can stop and resume any time.")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            self.scout_body_box.append(&p_card);
        } else if analyzed == 0 && games > 0 {
            let cta = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(12)
                .css_classes(["chess-stat-card"])
                .build();
            let txt = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(3)
                .hexpand(true)
                .build();
            txt.append(
                &gtk::Label::builder()
                    .label(format!("{games} games frozen — not analyzed yet"))
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["heading"])
                    .build(),
            );
            txt.append(
                &gtk::Label::builder()
                    .label("Snapshots only lock which 40 games belong to this report. Start Stockfish to compute opening exits, conversion, recovery, and critical moments.")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            let go = gtk::Button::builder()
                .label(format!("Analyze {games} games"))
                .valign(gtk::Align::Center)
                .sensitive(has_engine && !job_busy)
                .css_classes(["suggested-action"])
                .build();
            {
                let cb = Rc::clone(&self.on_action);
                go.connect_clicked(move |_| cb(GamesAction::AnalyzeActiveScout));
            }
            cta.append(&txt);
            cta.append(&go);
            self.scout_body_box.append(&cta);
        }

        // Concise Strength / Leak lead cards (skip redundant "Ready" placeholder when CTA is shown)
        let takeaways = if analyzed == 0 {
            Vec::new()
        } else {
            parse_scout_takeaways(report)
        };
        if !takeaways.is_empty() {
            let flow = gtk::FlowBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .homogeneous(true)
                .min_children_per_line(1)
                .max_children_per_line(2)
                .row_spacing(10)
                .column_spacing(10)
                .build();
            for t in takeaways {
                let card = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(4)
                    .css_classes(["chess-stat-card"])
                    .build();
                let badge_cls = match t.tone {
                    TakeawayTone::Strength => "grade-best",
                    TakeawayTone::Leak => "grade-blunder",
                    TakeawayTone::Neutral => "dim-label",
                };
                let badge_lbl = gtk::Label::builder()
                    .label(t.badge)
                    .halign(gtk::Align::Start)
                    .css_classes(["caption", "chess-pill", badge_cls])
                    .build();
                card.append(&badge_lbl);
                card.append(
                    &gtk::Label::builder()
                        .label(t.title)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["heading"])
                        .build(),
                );
                card.append(
                    &gtk::Label::builder()
                        .label(t.detail)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
                flow.insert(&card, -1);
            }
            self.scout_body_box.append(&flow);
        }

        // Top critical moments jumping into Study → Review
        let moments = parse_scout_moments(report);
        if !moments.is_empty() {
            let m_card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .css_classes(["chess-surface"])
                .build();
            let m_inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .margin_start(14)
                .margin_end(14)
                .margin_top(12)
                .margin_bottom(12)
                .build();
            m_inner.append(
                &gtk::Label::builder()
                    .label("Critical moments to revisit")
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .build(),
            );
            for m in moments.iter().take(6) {
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                let loss_str = m
                    .loss_cp
                    .map(|cp| format!("−{:.1} pawns", cp as f64 / 100.0))
                    .unwrap_or_else(|| m.label.clone());
                let lbl_col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .hexpand(true)
                    .build();
                lbl_col.append(
                    &gtk::Label::builder()
                        .label(format!(
                            "Played {} · best was {} (vs {})",
                            m.played, m.best, m.opponent
                        ))
                        .xalign(0.0)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .build(),
                );
                lbl_col.append(
                    &gtk::Label::builder()
                        .label(format!("{} · {loss_str}", title_case(&m.side)))
                        .xalign(0.0)
                        .css_classes(["caption", "dim-label", "tabular-nums"])
                        .build(),
                );
                row_box.append(&lbl_col);
                row_box.append(&gtk::Image::from_icon_name("go-next-symbolic"));
                let btn = gtk::Button::builder()
                    .child(&row_box)
                    .can_focus(false)
                    .css_classes(["flat", "chess-key-moment"])
                    .build();
                let gid = m.game_id;
                let node = m.node;
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| {
                    cb(GamesAction::OpenGame {
                        game_id: gid,
                        node,
                        open_review: true,
                    });
                });
                m_inner.append(&btn);
            }
            m_card.append(&m_inner);
            self.scout_body_box.append(&m_card);
        }

        // Collapsed details expander (conversion, recovery, clock pressure, opening table)
        let expander = gtk::Expander::builder()
            .label("Detailed metrics & openings")
            .expanded(false)
            .build();
        expander.set_child(Some(&build_scout_details_panel(report, palette)));
        let exp_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["chess-surface"])
            .build();
        let exp_wrap = gtk::Box::builder()
            .margin_start(14)
            .margin_end(14)
            .margin_top(10)
            .margin_bottom(10)
            .build();
        exp_wrap.append(&expander);
        exp_card.append(&exp_wrap);
        self.scout_body_box.append(&exp_card);
    }

    fn empty_library_card(&self) -> gtk::Box {
        let box_ = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .halign(gtk::Align::Center)
            .margin_top(52)
            .margin_bottom(52)
            .build();
        box_.append(
            &gtk::Label::builder()
                .label("No games imported yet")
                .css_classes(["title-3"])
                .build(),
        );
        box_.append(
            &gtk::Label::builder()
                .label("Import a local .pgn file, drop one onto the window, or connect a public Chess.com profile.")
                .wrap(true)
                .justify(gtk::Justification::Center)
                .css_classes(["dim-label"])
                .build(),
        );
        let btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk::Align::Center)
            .margin_top(6)
            .build();
        let imp = gtk::Button::builder()
            .label("Import PGN…")
            .css_classes(["pill", "suggested-action"])
            .build();
        {
            let cb = Rc::clone(&self.on_action);
            imp.connect_clicked(move |_| cb(GamesAction::ImportPgn));
        }
        let cc = gtk::Button::builder()
            .label("Connect Chess.com…")
            .css_classes(["pill"])
            .build();
        {
            let cb = Rc::clone(&self.on_action);
            cc.connect_clicked(move |_| cb(GamesAction::OpenAccountsDialog));
        }
        btns.append(&imp);
        btns.append(&cc);
        box_.append(&btns);
        box_
    }

    fn account_required_card(&self, st: &GamesState, title: &str, body: &str) -> gtk::Box {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-stat-card"])
            .margin_top(8)
            .build();
        card.append(
            &gtk::Label::builder()
                .label(title)
                .xalign(0.0)
                .css_classes(["heading"])
                .build(),
        );
        card.append(
            &gtk::Label::builder()
                .label(body)
                .xalign(0.0)
                .wrap(true)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .build();
        if let Some(acct) = st.preferred_account() {
            let sw = gtk::Button::builder()
                .label(format!("Switch to {}", acct.collection))
                .css_classes(["suggested-action"])
                .build();
            let col = acct.collection.clone();
            let cb = Rc::clone(&self.on_action);
            sw.connect_clicked(move |_| cb(GamesAction::SelectDatabase(col.clone())));
            row.append(&sw);
        }
        let btn = gtk::Button::builder()
            .label(if st.accounts.is_empty() {
                "Connect Chess.com…"
            } else {
                "Manage accounts…"
            })
            .css_classes(if st.preferred_account().is_none() {
                vec!["suggested-action"]
            } else {
                vec![]
            })
            .build();
        {
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| cb(GamesAction::OpenAccountsDialog));
        }
        row.append(&btn);
        card.append(&row);
        card
    }
}

fn build_scout_details_panel(report: &Json, palette: &OmarchyPalette) -> gtk::Box {
    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(10)
        .build();
    let s = &report["summary"];
    let compared = s["compared"].as_i64().unwrap_or(0);
    let avg_cp = if compared > 0 {
        format!(
            "{:.1}",
            s["cp_loss"].as_f64().unwrap_or(0.0) / compared as f64
        )
    } else {
        "—".into()
    };
    let op_cmp = s["opening_compared"].as_i64().unwrap_or(0);
    let op_cp = if op_cmp > 0 {
        format!(
            "{:.1}",
            s["opening_loss"].as_f64().unwrap_or(0.0) / op_cmp as f64
        )
    } else {
        "—".into()
    };
    let metrics = [
        ("Compared moves", compared.to_string()),
        ("Overall avg CP loss", avg_cp),
        ("Opening avg CP loss", op_cp),
        (
            "Advantage conversion",
            format!(
                "{} / {}",
                s["converted"].as_i64().unwrap_or(0),
                s["advantages"].as_i64().unwrap_or(0)
            ),
        ),
        (
            "Disadvantage recovery",
            format!(
                "{} / {}",
                s["recovered"].as_i64().unwrap_or(0),
                s["disadvantages"].as_i64().unwrap_or(0)
            ),
        ),
        (
            "Clock pressure games",
            format!(
                "{} / {} ({} behind on clock)",
                s["clock_pressure"].as_i64().unwrap_or(0),
                s["clock_recorded"].as_i64().unwrap_or(0),
                s["clock_behind"].as_i64().unwrap_or(0)
            ),
        ),
        ("Timeouts", s["timeouts"].as_i64().unwrap_or(0).to_string()),
    ];
    for (k, v) in metrics {
        let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        r.append(
            &gtk::Label::builder()
                .label(k)
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        r.append(
            &gtk::Label::builder()
                .label(v)
                .xalign(1.0)
                .css_classes(["caption", "tabular-nums"])
                .build(),
        );
        box_.append(&r);
    }

    if let Some(ops) = s["openings"].as_array()
        && !ops.is_empty()
    {
        box_.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        box_.append(
            &gtk::Label::builder()
                .label("SNAPSHOT OPENINGS")
                .xalign(0.0)
                .css_classes(["chess-section-label"])
                .build(),
        );
        for o in ops.iter().take(12) {
            let name = o["name"].as_str().unwrap_or("Unclassified");
            let side = o["side"].as_str().unwrap_or("white");
            let g = o["games"].as_u64().unwrap_or(0);
            let w = o["wins"].as_u64().unwrap_or(0);
            let d = o["draws"].as_u64().unwrap_or(0);
            let l = o["losses"].as_u64().unwrap_or(0);
            let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            r.append(
                &gtk::Box::builder()
                    .valign(gtk::Align::Center)
                    .css_classes([
                        "chess-side-dot",
                        if side == "black" { "black" } else { "white" },
                    ])
                    .build(),
            );
            r.append(
                &gtk::Label::builder()
                    .label(name)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["caption"])
                    .build(),
            );
            r.append(&wdl_bar_widget(w, d, l, 0, 74, 9, palette));
            r.append(
                &gtk::Label::builder()
                    .label(format!("{g}"))
                    .width_request(28)
                    .xalign(1.0)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            box_.append(&r);
        }
    }
    box_
}

// ── Chess.com Accounts & Rename Aliases Dialog ───────────────────────────────

pub enum AccountDialogAction {
    Connect(String),
    Sync { id: i64, full: bool },
    SaveAliases { id: i64, aliases: Vec<String> },
    Disconnect(i64),
}

pub fn show_accounts_dialog<F>(
    parent: &adw::ApplicationWindow,
    accounts: &[ChesscomAccount],
    job_busy: bool,
    on_action: F,
) where
    F: Fn(AccountDialogAction) + 'static,
{
    let on_action = Rc::new(on_action);
    let dialog = adw::Dialog::builder()
        .title("Chess.com Accounts")
        .content_width(500)
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_start(18)
        .margin_end(18)
        .margin_top(12)
        .margin_bottom(18)
        .build();

    // Connect public profile group
    let connect_group = adw::PreferencesGroup::builder()
        .title("Connect Public Profile")
        .description(
            "Uses the read-only Chess.com Published-Data API (no password or API key required).",
        )
        .build();
    let add_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(6)
        .build();
    let user_entry = gtk::Entry::builder()
        .placeholder_text("Chess.com username (e.g. hikaru)")
        .hexpand(true)
        .build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["caption", "error"])
        .margin_top(4)
        .build();
    let connect_btn = gtk::Button::builder()
        .label("Connect & Sync")
        .sensitive(!job_busy)
        .css_classes(["suggested-action"])
        .build();
    {
        let cb = Rc::clone(&on_action);
        let dlg = dialog.clone();
        let entry = user_entry.clone();
        let err = err_lbl.clone();
        let submit = move || {
            let raw = entry.text().trim().to_string();
            match chess_core::chesscom::username(&raw) {
                Ok(clean) => {
                    dlg.close();
                    cb(AccountDialogAction::Connect(clean));
                }
                Err(msg) => {
                    err.set_label(&msg);
                    err.set_visible(true);
                }
            }
        };
        let s2 = submit.clone();
        connect_btn.connect_clicked(move |_| submit());
        user_entry.connect_activate(move |_| s2());
    }
    add_box.append(&user_entry);
    add_box.append(&connect_btn);
    let wrap_add = gtk::Box::new(gtk::Orientation::Vertical, 2);
    wrap_add.append(&add_box);
    wrap_add.append(&err_lbl);
    connect_group.add(&wrap_add);
    content.append(&connect_group);

    // Linked accounts list + rename alias editor
    let list_group = adw::PreferencesGroup::builder()
        .title("Linked Profiles &amp; Rename Aliases")
        .description("Add prior usernames if you renamed your Chess.com account so older games match your side.")
        .build();
    if accounts.is_empty() {
        list_group.add(
            &adw::ActionRow::builder()
                .title("No Chess.com accounts linked")
                .subtitle("Enter a public username above to import your monthly archives.")
                .use_markup(false)
                .build(),
        );
    } else {
        for acct in accounts {
            let sync_txt = acct
                .last_sync
                .map(|t| format!("last sync {}", format_unix_date(t)))
                .unwrap_or_else(|| "never synced".into());
            let status_txt = if !acct.connected {
                format!("{} games · disconnected · {sync_txt}", acct.games)
            } else if let Some(ref e) = acct.last_error {
                format!("{} games · {sync_txt} · error: {e}", acct.games)
            } else {
                format!("{} games · {sync_txt}", acct.games)
            };

            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .css_classes(["chess-stat-card"])
                .margin_top(4)
                .build();
            let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let title_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(1)
                .hexpand(true)
                .build();
            title_col.append(
                &gtk::Label::builder()
                    .label(&acct.username)
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .build(),
            );
            title_col.append(
                &gtk::Label::builder()
                    .label(status_txt)
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            top.append(&title_col);

            let sync_now = gtk::Button::builder()
                .label("Sync")
                .sensitive(!job_busy)
                .valign(gtk::Align::Center)
                .build();
            {
                let id = acct.id;
                let cb = Rc::clone(&on_action);
                let dlg = dialog.clone();
                sync_now.connect_clicked(move |_| {
                    dlg.close();
                    cb(AccountDialogAction::Sync { id, full: false });
                });
            }
            let full_sync = gtk::Button::builder()
                .label("Full")
                .tooltip_text("Re-check all historical monthly archives")
                .sensitive(!job_busy)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            {
                let id = acct.id;
                let cb = Rc::clone(&on_action);
                let dlg = dialog.clone();
                full_sync.connect_clicked(move |_| {
                    dlg.close();
                    cb(AccountDialogAction::Sync { id, full: true });
                });
            }
            top.append(&sync_now);
            top.append(&full_sync);
            if acct.connected {
                let disc = gtk::Button::builder()
                    .icon_name("window-close-symbolic")
                    .tooltip_text("Disconnect account (keeps local games)")
                    .sensitive(!job_busy)
                    .valign(gtk::Align::Center)
                    .css_classes(["flat", "destructive-action"])
                    .build();
                let id = acct.id;
                let cb = Rc::clone(&on_action);
                let dlg = dialog.clone();
                disc.connect_clicked(move |_| {
                    dlg.close();
                    cb(AccountDialogAction::Disconnect(id));
                });
                top.append(&disc);
            }
            card.append(&top);

            // Rename aliases row
            let alias_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let alias_entry = gtk::Entry::builder()
                .text(acct.aliases.join(", "))
                .placeholder_text("Prior usernames (comma-separated)")
                .hexpand(true)
                .build();
            let save_alias = gtk::Button::builder()
                .label("Save aliases")
                .css_classes(["flat"])
                .build();
            {
                let id = acct.id;
                let entry = alias_entry.clone();
                let cb = Rc::clone(&on_action);
                save_alias.connect_clicked(move |_| {
                    let list: Vec<String> = entry
                        .text()
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    cb(AccountDialogAction::SaveAliases { id, aliases: list });
                });
            }
            alias_row.append(&alias_entry);
            alias_row.append(&save_alias);
            card.append(&alias_row);

            list_group.add(&card);
        }
    }
    content.append(&list_group);

    let scroller = gtk::ScrolledWindow::builder()
        .propagate_natural_height(true)
        .max_content_height(560)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&content)
        .build();
    toolbar.set_content(Some(&scroller));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
    user_entry.grab_focus();
}

// ── Small UI helpers ─────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserSide {
    White,
    Black,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserOutcome {
    Win,
    Loss,
    Draw,
    Unfinished,
}

fn user_side_in_game(g: &GameSummary, account: Option<&ChesscomAccount>) -> Option<UserSide> {
    let acct = account?;
    let matches_user = |name: &str| {
        name.eq_ignore_ascii_case(&acct.username)
            || acct.aliases.iter().any(|a| name.eq_ignore_ascii_case(a))
    };
    match (matches_user(&g.white), matches_user(&g.black)) {
        (true, false) => Some(UserSide::White),
        (false, true) => Some(UserSide::Black),
        _ => None,
    }
}

fn user_outcome(side: UserSide, result: &str) -> UserOutcome {
    match (side, result) {
        (UserSide::White, "1-0") | (UserSide::Black, "0-1") => UserOutcome::Win,
        (UserSide::White, "0-1") | (UserSide::Black, "1-0") => UserOutcome::Loss,
        (_, "1/2-1/2") => UserOutcome::Draw,
        _ => UserOutcome::Unfinished,
    }
}

fn format_matchup(g: &GameSummary, user_side: Option<UserSide>) -> String {
    match user_side {
        Some(UserSide::White) => format!("White vs {}", g.black),
        Some(UserSide::Black) => format!("Black vs {}", g.white),
        None => format!("{} – {}", g.white, g.black),
    }
}

fn kpi_card(title: &str, value: &str, subtitle: &str, extra: Option<gtk::Widget>) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .css_classes(["chess-kpi-card"])
        .build();
    card.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .css_classes(["chess-section-label"])
            .build(),
    );
    card.append(
        &gtk::Label::builder()
            .label(value)
            .xalign(0.0)
            .css_classes(["chess-kpi-value"])
            .build(),
    );
    if let Some(w) = extra {
        w.set_halign(gtk::Align::Start);
        card.append(&w);
    }
    card.append(
        &gtk::Label::builder()
            .label(subtitle)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build(),
    );
    card
}

fn col_header(text: &str, hexpand: bool, xalign: f32, width_request: i32) -> gtk::Label {
    let mut b = gtk::Label::builder()
        .label(text)
        .xalign(xalign)
        .hexpand(hexpand)
        .css_classes(["chess-section-label"]);
    if width_request > 0 {
        b = b.width_request(width_request);
    }
    b.build()
}

fn info_popover_button(text: &str) -> gtk::MenuButton {
    let pop = gtk::Popover::new();
    let lbl = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .max_width_chars(44)
        .xalign(0.0)
        .margin_start(10)
        .margin_end(10)
        .margin_top(8)
        .margin_bottom(8)
        .css_classes(["caption"])
        .build();
    pop.set_child(Some(&lbl));
    gtk::MenuButton::builder()
        .icon_name("dialog-information-symbolic")
        .popover(&pop)
        .css_classes(["flat", "circular"])
        .can_focus(false)
        .tooltip_text("About verdict thresholds")
        .build()
}

fn clear_box(box_: &gtk::Box) {
    while let Some(child) = box_.first_child() {
        box_.remove(&child);
    }
}

fn clear_flowbox(fb: &gtk::FlowBox) {
    while let Some(child) = fb.first_child() {
        fb.remove(&child);
    }
}
