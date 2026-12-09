//! Toolkit-independent state model and JSON/data projections for the **Games** hub
//! (`Games` · `Overview` · `Openings` · `Insights` · `Scout`).

use crate::GenCounter;
use chess_core::{
    chesscom::StatsFilter,
    insights::Insights,
    openings,
    store::{Filters, SearchResult},
};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};

/// Page size matching `chess_core::store::search`'s hardcoded `LIMIT 50`.
pub const GAMES_PAGE_SIZE: i64 = 50;

/// Maximum number of games allowed in a manual batch engine review.
pub const MAX_BATCH_SELECT: usize = 10;

/// Sub-tabs inside the Games hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GamesTab {
    #[default]
    Games,
    Overview,
    Openings,
    Insights,
    Scout,
}

impl GamesTab {
    pub const ALL: [Self; 5] = [
        Self::Games,
        Self::Overview,
        Self::Openings,
        Self::Insights,
        Self::Scout,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Games => "games",
            Self::Overview => "overview",
            Self::Openings => "openings",
            Self::Insights => "insights",
            Self::Scout => "scout",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Games => "Games",
            Self::Overview => "Overview",
            Self::Openings => "Openings",
            Self::Insights => "Insights",
            Self::Scout => "Scout",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "games" => Some(Self::Games),
            "overview" => Some(Self::Overview),
            "openings" => Some(Self::Openings),
            "insights" => Some(Self::Insights),
            "scout" => Some(Self::Scout),
            _ => None,
        }
    }
}

/// Quick date range presets shown directly on `Games → Overview`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateRangePreset {
    Days7,
    Days30,
    Days90,
    Year1,
    Ytd,
    All,
}

impl DateRangePreset {
    pub const ALL: [Self; 6] = [
        Self::Days7,
        Self::Days30,
        Self::Days90,
        Self::Year1,
        Self::Ytd,
        Self::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
            Self::Year1 => "1y",
            Self::Ytd => "YTD",
            Self::All => "All",
        }
    }

    /// Computes inclusive `(date_from, date_to)` strings (`YYYY-MM-DD`, UTC) relative to `now_unix`.
    pub fn range_utc(self, now_unix: i64) -> (String, String) {
        let today_days = now_unix.div_euclid(86_400);
        let fmt = |d: i64| {
            let (y, m, day) = civil_from_days(d);
            format!("{y:04}-{m:02}-{day:02}")
        };
        match self {
            Self::Days7 => (fmt(today_days - 6), String::new()),
            Self::Days30 => (fmt(today_days - 29), String::new()),
            Self::Days90 => (fmt(today_days - 89), String::new()),
            Self::Year1 => (fmt(today_days - 364), String::new()),
            Self::Ytd => {
                let (y, _, _) = civil_from_days(today_days);
                (format!("{y:04}-01-01"), String::new())
            }
            Self::All => (String::new(), String::new()),
        }
    }

    /// Detects whether `(date_from, date_to)` matches one of the standard presets.
    pub fn detect(date_from: &str, date_to: &str, now_unix: i64) -> Option<Self> {
        let df = date_from.trim().replace('.', "-");
        let dt = date_to.trim().replace('.', "-");
        Self::ALL.into_iter().find(|&p| {
            let (pf, pt) = p.range_utc(now_unix);
            df == pf && dt == pt
        })
    }
}

/// Toggleable trend chart displayed inside `Games → Overview`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverviewChartMode {
    #[default]
    Rating,
    Accuracy,
    Activity,
}

impl OverviewChartMode {
    pub const ALL: [Self; 3] = [Self::Rating, Self::Accuracy, Self::Activity];

    pub fn title(self) -> &'static str {
        match self {
            Self::Rating => "Rating",
            Self::Accuracy => "Accuracy",
            Self::Activity => "Activity",
        }
    }
}

/// Secondary breakdown switcher in `Games → Overview` (only one open at a time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BreakdownKind {
    #[default]
    TimeClass,
    Color,
    Termination,
    Weekday,
    OpponentStrength,
    Length,
}

impl BreakdownKind {
    pub const ALL: [Self; 6] = [
        Self::TimeClass,
        Self::Color,
        Self::Termination,
        Self::Weekday,
        Self::OpponentStrength,
        Self::Length,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::TimeClass => "By time",
            Self::Color => "By colour",
            Self::Termination => "Termination",
            Self::Weekday => "Weekday",
            Self::OpponentStrength => "Opponent rating",
            Self::Length => "Game length",
        }
    }
}

/// Sort key for the `Games → Openings` table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpeningSort {
    #[default]
    Games,
    Score,
    Accuracy,
    Name,
}

impl OpeningSort {
    pub const ALL: [Self; 4] = [Self::Games, Self::Score, Self::Accuracy, Self::Name];

    pub fn title(self) -> &'static str {
        match self {
            Self::Games => "Games",
            Self::Score => "Score",
            Self::Accuracy => "Accuracy",
            Self::Name => "Name",
        }
    }
}

/// Typed representation of a Chess.com account row returned by `chesscom::accounts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChesscomAccount {
    pub id: i64,
    pub username: String,
    pub collection: String,
    pub connected: bool,
    pub last_sync: Option<i64>,
    pub last_error: Option<String>,
    pub games: u64,
    pub aliases: Vec<String>,
}

pub fn parse_accounts(rows: &[Json]) -> Vec<ChesscomAccount> {
    rows.iter()
        .filter_map(|v| {
            let id = v["id"].as_i64()?;
            let username = v["username"].as_str()?.to_string();
            let collection = v["collection"].as_str()?.to_string();
            let aliases = v["aliases"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Some(ChesscomAccount {
                id,
                username,
                collection,
                connected: v["connected"].as_bool().unwrap_or(false),
                last_sync: v["last_sync"].as_i64(),
                last_error: v["last_error"].as_str().map(String::from),
                games: v["games"].as_u64().unwrap_or(0),
                aliases,
            })
        })
        .collect()
}

/// Canonical display/selection order for time-control speed filters.
pub const SPEED_ORDER: &[&str] = &["classical", "rapid", "blitz", "bullet", "daily"];

/// Identifier for removable active filter chips rendered below the toolbar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterChipKey {
    Speed(String),
    Side,
    Search,
    Result,
    Eco,
    Date,
    Elo,
    Moves,
    Rated,
    Event,
    Variations,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterChip {
    pub key: FilterChipKey,
    pub label: String,
}

/// Shared filter state across all `Games` hub sub-tabs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameFilterState {
    pub database: Option<String>,
    /// Canonical subset of `"classical"`, `"rapid"`, `"blitz"`, `"bullet"`, `"daily"`.
    /// Empty means all speeds.
    pub time_categories: Vec<String>,
    /// One of `"white"`, `"black"`.
    pub side: Option<String>,
    pub search_query: String,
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

impl GameFilterState {
    pub fn has_speed(&self, speed: &str) -> bool {
        self.time_categories
            .iter()
            .any(|s| s.eq_ignore_ascii_case(speed))
    }

    pub fn toggle_speed(&mut self, speed: &str, active: bool) {
        let key = speed.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        self.time_categories.retain(|s| s != &key);
        if active {
            self.time_categories.push(key);
        }
        self.normalize_speeds();
    }

    pub fn set_single_speed(&mut self, speed: Option<String>) {
        self.time_categories.clear();
        if let Some(s) = speed.map(|v| v.trim().to_ascii_lowercase())
            && !s.is_empty()
        {
            self.time_categories.push(s);
        }
        self.normalize_speeds();
    }

    pub fn clear_speeds(&mut self) {
        self.time_categories.clear();
    }

    fn normalize_speeds(&mut self) {
        let mut seen = BTreeSet::new();
        self.time_categories
            .retain(|s| !s.is_empty() && seen.insert(s.clone()));
        self.time_categories.sort_by_key(|s| {
            SPEED_ORDER
                .iter()
                .position(|k| *k == s.as_str())
                .unwrap_or(SPEED_ORDER.len())
        });
    }

    pub fn speeds_button_label(&self) -> String {
        match self.time_categories.as_slice() {
            [] => "All speeds".into(),
            [one] => title_case(one),
            [a, b] => format!("{}, {}", title_case(a), title_case(b)),
            many => format!("{} speeds", many.len()),
        }
    }

    pub fn speeds_tooltip(&self) -> String {
        if self.time_categories.is_empty() {
            "Filter by time control (all speeds)".into()
        } else {
            let list = self
                .time_categories
                .iter()
                .map(|s| title_case(s))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Time controls: {list}")
        }
    }

    pub fn advanced_count(&self) -> usize {
        let mut n = 0;
        if self.result.is_some() {
            n += 1;
        }
        if !self.eco_from.trim().is_empty() || !self.eco_to.trim().is_empty() {
            n += 1;
        }
        if !self.date_from.trim().is_empty() || !self.date_to.trim().is_empty() {
            n += 1;
        }
        if self.min_elo.is_some() || self.max_elo.is_some() {
            n += 1;
        }
        if self.min_moves.is_some() || self.max_moves.is_some() {
            n += 1;
        }
        if self.rated.is_some() {
            n += 1;
        }
        if !self.event.trim().is_empty() {
            n += 1;
        }
        if self.variations {
            n += 1;
        }
        n
    }

    pub fn active_chips(&self) -> Vec<FilterChip> {
        let mut chips = Vec::new();
        for speed in &self.time_categories {
            chips.push(FilterChip {
                key: FilterChipKey::Speed(speed.clone()),
                label: format!("Speed: {}", title_case(speed)),
            });
        }
        if let Some(ref side) = self.side {
            chips.push(FilterChip {
                key: FilterChipKey::Side,
                label: format!("Side: {}", title_case(side)),
            });
        }
        let q = self.search_query.trim();
        if !q.is_empty() {
            chips.push(FilterChip {
                key: FilterChipKey::Search,
                label: format!("Player: {q}"),
            });
        }
        if let Some(ref res) = self.result {
            let pretty = if res == "1/2-1/2" {
                "½-½"
            } else {
                res.as_str()
            };
            chips.push(FilterChip {
                key: FilterChipKey::Result,
                label: format!("Result: {pretty}"),
            });
        }
        let ef = self.eco_from.trim();
        let et = self.eco_to.trim();
        if !ef.is_empty() || !et.is_empty() {
            let range = match (ef.is_empty(), et.is_empty()) {
                (false, false) if ef.eq_ignore_ascii_case(et) => ef.to_ascii_uppercase(),
                (false, false) => {
                    format!("{}–{}", ef.to_ascii_uppercase(), et.to_ascii_uppercase())
                }
                (false, true) => format!("≥ {}", ef.to_ascii_uppercase()),
                (true, false) => format!("≤ {}", et.to_ascii_uppercase()),
                (true, true) => String::new(),
            };
            chips.push(FilterChip {
                key: FilterChipKey::Eco,
                label: format!("ECO: {range}"),
            });
        }
        let df = self.date_from.trim();
        let dt = self.date_to.trim();
        if !df.is_empty() || !dt.is_empty() {
            let label = match (df.is_empty(), dt.is_empty()) {
                (false, false) => format!("Date: {df} – {dt}"),
                (false, true) => format!("From: {df}"),
                (true, false) => format!("Until: {dt}"),
                (true, true) => String::new(),
            };
            chips.push(FilterChip {
                key: FilterChipKey::Date,
                label,
            });
        }
        if self.min_elo.is_some() || self.max_elo.is_some() {
            let label = match (self.min_elo, self.max_elo) {
                (Some(a), Some(b)) => format!("Elo: {a}–{b}"),
                (Some(a), None) => format!("Elo ≥ {a}"),
                (None, Some(b)) => format!("Elo ≤ {b}"),
                (None, None) => String::new(),
            };
            chips.push(FilterChip {
                key: FilterChipKey::Elo,
                label,
            });
        }
        if self.min_moves.is_some() || self.max_moves.is_some() {
            let label = match (self.min_moves, self.max_moves) {
                (Some(a), Some(b)) => format!("Moves: {a}–{b}"),
                (Some(a), None) => format!("Moves ≥ {a}"),
                (None, Some(b)) => format!("Moves ≤ {b}"),
                (None, None) => String::new(),
            };
            chips.push(FilterChip {
                key: FilterChipKey::Moves,
                label,
            });
        }
        if let Some(rated) = self.rated {
            chips.push(FilterChip {
                key: FilterChipKey::Rated,
                label: if rated {
                    "Rated only".into()
                } else {
                    "Casual only".into()
                },
            });
        }
        let ev = self.event.trim();
        if !ev.is_empty() {
            chips.push(FilterChip {
                key: FilterChipKey::Event,
                label: format!("Event: {ev}"),
            });
        }
        if self.variations {
            chips.push(FilterChip {
                key: FilterChipKey::Variations,
                label: "Include variations".into(),
            });
        }
        chips
    }

    pub fn remove_chip(&mut self, key: FilterChipKey) {
        match key {
            FilterChipKey::Speed(speed) => self.time_categories.retain(|s| s != &speed),
            FilterChipKey::Side => self.side = None,
            FilterChipKey::Search => self.search_query.clear(),
            FilterChipKey::Result => self.result = None,
            FilterChipKey::Eco => {
                self.eco_from.clear();
                self.eco_to.clear();
            }
            FilterChipKey::Date => {
                self.date_from.clear();
                self.date_to.clear();
            }
            FilterChipKey::Elo => {
                self.min_elo = None;
                self.max_elo = None;
            }
            FilterChipKey::Moves => {
                self.min_moves = None;
                self.max_moves = None;
            }
            FilterChipKey::Rated => self.rated = None,
            FilterChipKey::Event => self.event.clear(),
            FilterChipKey::Variations => self.variations = false,
        }
    }

    pub fn clear_advanced(&mut self) {
        self.result = None;
        self.eco_from.clear();
        self.eco_to.clear();
        self.date_from.clear();
        self.date_to.clear();
        self.min_elo = None;
        self.max_elo = None;
        self.min_moves = None;
        self.max_moves = None;
        self.rated = None;
        self.event.clear();
        self.variations = false;
    }

    pub fn clear_all(&mut self) {
        self.time_categories.clear();
        self.side = None;
        self.search_query.clear();
        self.clear_advanced();
    }

    /// Converts to `chess_core::store::Filters` for paginated database queries (`LIMIT 50`).
    pub fn to_store_filters(&self, account_id: Option<i64>, offset: i64) -> Option<Filters> {
        let collection = self.database.clone()?;
        let q = self.search_query.trim();
        let query = (!q.is_empty()).then(|| q.to_string());
        // Preserve `chesscom_account` and user side when searching so filtering by
        // opponent, opening name, or ECO keeps "As White" / "As Black" anchored to the account.
        let (chesscom_account, color) = if let Some(aid) = account_id {
            (Some(aid), self.side.clone())
        } else {
            (None, None)
        };
        let mut store_speeds: Vec<String> = Vec::new();
        for s in &self.time_categories {
            let mapped = match s.as_str() {
                "classical" | "rapid" | "blitz" | "bullet" | "unknown" => Some(s.as_str()),
                "daily" => Some("classical"),
                _ => None,
            };
            if let Some(cat) = mapped
                && !store_speeds.iter().any(|existing| existing == cat)
            {
                store_speeds.push(cat.to_string());
            }
        }
        store_speeds.sort();
        let (store_speed, store_speed_list) = match store_speeds.len() {
            0 => (None, Vec::new()),
            1 => (Some(store_speeds.remove(0)), Vec::new()),
            _ => (None, store_speeds),
        };
        let non_empty = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        let eco_clean = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_ascii_uppercase())
        };
        let pgn_date = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.replace('-', "."))
        };
        Some(Filters {
            collection,
            fen: None,
            variations: self.variations,
            games_only: true,
            player: None,
            query,
            chesscom_account,
            color,
            eco_from: eco_clean(&self.eco_from),
            eco_to: eco_clean(&self.eco_to),
            date_from: pgn_date(&self.date_from),
            date_to: pgn_date(&self.date_to),
            event: non_empty(&self.event),
            result: self.result.clone(),
            time_category: store_speed,
            time_categories: store_speed_list,
            min_elo: self.min_elo,
            max_elo: self.max_elo,
            min_plies: self
                .min_moves
                .map(|m| m.saturating_mul(2).saturating_sub(1).max(0)),
            max_plies: self.max_moves.map(|m| m.saturating_mul(2)),
            annotation: None,
            offset: offset.max(0),
        })
    }

    /// Converts to `chess_core::chesscom::StatsFilter` for `Overview`, `Openings`, `Insights`, and `Scout`.
    pub fn to_stats_filter(&self, account_id: i64) -> StatsFilter {
        let mut classes: Vec<String> = Vec::new();
        for s in &self.time_categories {
            let mapped = match s.as_str() {
                "rapid" | "blitz" | "bullet" | "daily" => Some(s.as_str()),
                "classical" => Some("daily"),
                _ => None,
            };
            if let Some(tc) = mapped
                && !classes.iter().any(|existing| existing == tc)
            {
                classes.push(tc.to_string());
            }
        }
        classes.sort();
        let (time_class, time_classes) = match classes.len() {
            0 => (None, Vec::new()),
            1 => (Some(classes.remove(0)), Vec::new()),
            _ => (None, classes),
        };
        StatsFilter {
            account: account_id,
            time_class,
            time_classes,
            side: self.side.clone(),
            from: parse_date_start_utc(&self.date_from),
            to: parse_date_end_exclusive_utc(&self.date_to),
            rated: self.rated,
            offset: 0,
        }
    }
}

/// Complete state for the Games hub.
#[derive(Clone, Debug)]
pub struct GamesState {
    pub active_tab: GamesTab,
    pub databases: Vec<(String, u64)>,
    pub accounts: Vec<ChesscomAccount>,
    pub filters: GameFilterState,
    pub page_offset: i64,
    pub search_result: Option<SearchResult>,
    pub search_error: Option<String>,
    pub selected_ids: BTreeSet<i64>,

    pub stats_json: Option<Json>,
    pub stats_error: Option<String>,
    pub chart_mode: OverviewChartMode,
    pub breakdown: BreakdownKind,

    pub openings_by_family: bool,
    pub openings_min_games: u64,
    pub openings_sort: OpeningSort,
    pub openings_desc: bool,

    pub insights_by_line: bool,
    pub insights: Option<Insights>,
    pub insights_error: Option<String>,

    pub scout_reports: Vec<ScoutListItem>,
    pub active_scout_id: Option<i64>,
    pub scout_report: Option<Json>,
    pub scout_error: Option<String>,

    pub list_gen: GenCounter,
    pub stats_gen: GenCounter,
    pub insights_gen: GenCounter,
    pub scout_gen: GenCounter,
}

impl Default for GamesState {
    fn default() -> Self {
        Self {
            active_tab: GamesTab::Games,
            databases: Vec::new(),
            accounts: Vec::new(),
            filters: GameFilterState::default(),
            page_offset: 0,
            search_result: None,
            search_error: None,
            selected_ids: BTreeSet::new(),
            stats_json: None,
            stats_error: None,
            chart_mode: OverviewChartMode::Rating,
            breakdown: BreakdownKind::TimeClass,
            openings_by_family: true,
            openings_min_games: 1,
            openings_sort: OpeningSort::Games,
            openings_desc: true,
            insights_by_line: false,
            insights: None,
            insights_error: None,
            scout_reports: Vec::new(),
            active_scout_id: None,
            scout_report: None,
            scout_error: None,
            list_gen: GenCounter::default(),
            stats_gen: GenCounter::default(),
            insights_gen: GenCounter::default(),
            scout_gen: GenCounter::default(),
        }
    }
}

impl GamesState {
    /// Returns the Chess.com account linked to the currently selected database, if any.
    pub fn active_account(&self) -> Option<&ChesscomAccount> {
        let db = self.filters.database.as_deref()?;
        self.accounts.iter().find(|a| a.collection == db)
    }

    /// Returns the primary connected account (or first account) for quick-switch hints.
    pub fn preferred_account(&self) -> Option<&ChesscomAccount> {
        self.accounts
            .iter()
            .find(|a| a.connected)
            .or_else(|| self.accounts.first())
    }

    /// Toggles a game ID in the manual batch-review selection (max `MAX_BATCH_SELECT`).
    /// Returns `false` if rejected because the cap was reached.
    pub fn toggle_selected(&mut self, game_id: i64) -> bool {
        if self.selected_ids.remove(&game_id) {
            return true;
        }
        if self.selected_ids.len() >= MAX_BATCH_SELECT {
            return false;
        }
        self.selected_ids.insert(game_id);
        true
    }

    pub fn set_opening_sort(&mut self, key: OpeningSort) {
        if self.openings_sort == key {
            self.openings_desc = !self.openings_desc;
        } else {
            self.openings_sort = key;
            self.openings_desc = key != OpeningSort::Name;
        }
    }

    pub fn reset_page_and_selection(&mut self) {
        self.page_offset = 0;
        self.selected_ids.clear();
    }

    pub fn sync_databases(
        &mut self,
        dbs: Vec<(String, u64)>,
        accounts: Vec<ChesscomAccount>,
        preferred_db: Option<&str>,
    ) {
        self.databases = dbs;
        self.accounts = accounts;
        let still_exists = self
            .filters
            .database
            .as_deref()
            .is_some_and(|cur| self.databases.iter().any(|(n, _)| n == cur));
        if !still_exists {
            self.filters.database = preferred_db
                .filter(|p| self.databases.iter().any(|(n, _)| n == p))
                .map(String::from)
                .or_else(|| {
                    self.accounts
                        .iter()
                        .find(|a| {
                            a.connected && self.databases.iter().any(|(n, _)| n == &a.collection)
                        })
                        .map(|a| a.collection.clone())
                })
                .or_else(|| self.databases.first().map(|(n, _)| n.clone()));
            self.reset_page_and_selection();
        }
    }
}

/// 4 headline KPI metrics rendered at the top of `Games → Overview`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KpiSummary {
    pub games: u64,
    pub wins: u64,
    pub draws: u64,
    pub losses: u64,
    pub score_pct: f64,
    pub latest_rating: Option<i64>,
    pub rating_delta: Option<i64>,
    pub avg_accuracy: Option<f64>,
    pub mean_cp_loss: Option<f64>,
    pub analyzed_games: i64,
    pub longest_win_streak: i64,
    pub avg_moves: Option<f64>,
    pub avg_opponent: Option<f64>,
}

/// One bucket point plotted in the Cairo `TrendChartWidget`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartSeriesPoint {
    pub label: String,
    pub value: f64,
    pub detail: String,
}

/// Actionable `Games` filter produced by clicking a supported `Overview` breakdown row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BreakdownDrilldown {
    TimeClass(String),
    Side(String),
    MoveRange { min: Option<i64>, max: Option<i64> },
}

/// One row in the `Games → Overview` secondary breakdown table.
#[derive(Clone, Debug, PartialEq)]
pub struct BreakdownRow {
    pub key: String,
    pub label: String,
    pub games: u64,
    pub wins: u64,
    pub draws: u64,
    pub losses: u64,
    pub accuracy: Option<f64>,
}

impl BreakdownRow {
    pub fn score_pct(&self) -> f64 {
        score_percent(self.wins, self.draws, self.games)
    }

    pub fn drilldown(&self, kind: BreakdownKind) -> Option<BreakdownDrilldown> {
        match kind {
            BreakdownKind::TimeClass => {
                let k = self.key.to_lowercase();
                matches!(k.as_str(), "rapid" | "blitz" | "bullet" | "daily")
                    .then_some(BreakdownDrilldown::TimeClass(k))
            }
            BreakdownKind::Color => {
                let k = self.key.to_lowercase();
                matches!(k.as_str(), "white" | "black").then_some(BreakdownDrilldown::Side(k))
            }
            BreakdownKind::Length => match self.key.as_str() {
                "1–20 moves" => Some(BreakdownDrilldown::MoveRange {
                    min: Some(1),
                    max: Some(20),
                }),
                "21–40 moves" => Some(BreakdownDrilldown::MoveRange {
                    min: Some(21),
                    max: Some(40),
                }),
                "41–60 moves" => Some(BreakdownDrilldown::MoveRange {
                    min: Some(41),
                    max: Some(60),
                }),
                "61+ moves" => Some(BreakdownDrilldown::MoveRange {
                    min: Some(61),
                    max: None,
                }),
                _ => None,
            },
            BreakdownKind::Termination
            | BreakdownKind::Weekday
            | BreakdownKind::OpponentStrength => None,
        }
    }
}

/// One White or Black opening row inside `Games → Openings`.
#[derive(Clone, Debug, PartialEq)]
pub struct OpeningRow {
    pub side: String,
    pub name: String,
    pub eco_from: Option<String>,
    pub eco_to: Option<String>,
    pub games: u64,
    pub wins: u64,
    pub draws: u64,
    pub losses: u64,
    pub accuracy: Option<f64>,
    pub score_pct: f64,
}

#[derive(Default)]
struct AccGroup {
    games: u64,
    wins: u64,
    draws: u64,
    losses: u64,
    acc_sum: f64,
    acc_n: u64,
    rating: Option<i64>,
    rating_weight: u64,
}

impl AccGroup {
    fn from_json(v: &Json) -> Self {
        Self {
            games: v["games"].as_u64().unwrap_or(0),
            wins: v["wins"].as_u64().unwrap_or(0),
            draws: v["draws"].as_u64().unwrap_or(0),
            losses: v["losses"].as_u64().unwrap_or(0),
            acc_sum: v["accuracy_sum"].as_f64().unwrap_or(0.0),
            acc_n: v["accuracy_games"].as_u64().unwrap_or(0),
            rating: v["rating"].as_i64(),
            rating_weight: v["games"].as_u64().unwrap_or(0),
        }
    }

    fn merge(&mut self, other: &Self) {
        self.games = self.games.saturating_add(other.games);
        self.wins = self.wins.saturating_add(other.wins);
        self.draws = self.draws.saturating_add(other.draws);
        self.losses = self.losses.saturating_add(other.losses);
        self.acc_sum += other.acc_sum;
        self.acc_n = self.acc_n.saturating_add(other.acc_n);
        if let Some(r) = other.rating
            && (self.rating.is_none() || other.rating_weight >= self.rating_weight)
        {
            self.rating = Some(r);
            self.rating_weight = other.rating_weight;
        }
    }

    fn avg_accuracy(&self) -> Option<f64> {
        (self.acc_n > 0).then(|| self.acc_sum / self.acc_n as f64)
    }
}

pub fn score_percent(wins: u64, draws: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    ((wins as f64) + (draws as f64) * 0.5) * 100.0 / (total as f64)
}

/// Extracts KPI cards, selected trend series, and selected breakdown rows from `chesscom::statistics`.
pub fn parse_overview_stats(
    stats: &Json,
    chart_mode: OverviewChartMode,
    breakdown: BreakdownKind,
) -> (KpiSummary, Vec<ChartSeriesPoint>, Vec<BreakdownRow>) {
    let tot = AccGroup::from_json(&stats["total"]);

    // Aggregate `groups.months` ("YYYY-MM · speed") by "YYYY-MM" chronologically.
    let mut by_month: BTreeMap<String, AccGroup> = BTreeMap::new();
    if let Some(months) = stats["groups"]["months"].as_object() {
        for (key, val) in months {
            let month = key.split(" · ").next().unwrap_or(key).trim().to_string();
            let g = AccGroup::from_json(val);
            by_month.entry(month).or_default().merge(&g);
        }
    }

    let rating_points: Vec<(String, i64, u64)> = by_month
        .iter()
        .filter_map(|(m, g)| g.rating.map(|r| (m.clone(), r, g.games)))
        .collect();
    let latest_rating = rating_points.last().map(|(_, r, _)| *r).or_else(|| {
        stats["games"]
            .as_array()
            .and_then(|arr| arr.iter().find_map(|g| g["rating"].as_i64()))
    });
    let rating_delta = if rating_points.len() >= 2 {
        Some(rating_points.last().unwrap().1 - rating_points.first().unwrap().1)
    } else {
        None
    };

    let kpi = KpiSummary {
        games: tot.games,
        wins: tot.wins,
        draws: tot.draws,
        losses: tot.losses,
        score_pct: score_percent(tot.wins, tot.draws, tot.games),
        latest_rating,
        rating_delta,
        avg_accuracy: tot.avg_accuracy(),
        mean_cp_loss: stats["mean_cp_loss"].as_f64(),
        analyzed_games: stats["analyzed_games"].as_i64().unwrap_or(0),
        longest_win_streak: stats["longest_win_streak"].as_i64().unwrap_or(0),
        avg_moves: stats["average_moves"].as_f64(),
        avg_opponent: stats["average_opponent"].as_f64(),
    };

    let series: Vec<ChartSeriesPoint> = match chart_mode {
        OverviewChartMode::Rating => rating_points
            .into_iter()
            .map(|(m, r, n)| ChartSeriesPoint {
                label: short_month(&m),
                value: r as f64,
                detail: format!("{m}: {r} ({n} games)"),
            })
            .collect(),
        OverviewChartMode::Accuracy => by_month
            .iter()
            .filter_map(|(m, g)| {
                let acc = g.avg_accuracy()?;
                Some(ChartSeriesPoint {
                    label: short_month(m),
                    value: acc,
                    detail: format!("{m}: {acc:.1}% ({} rated)", g.acc_n),
                })
            })
            .collect(),
        OverviewChartMode::Activity => by_month
            .iter()
            .map(|(m, g)| ChartSeriesPoint {
                label: short_month(m),
                value: g.games as f64,
                detail: format!(
                    "{m}: {} games (W {} · D {} · L {})",
                    g.games, g.wins, g.draws, g.losses
                ),
            })
            .collect(),
    };

    let group_key = match breakdown {
        BreakdownKind::TimeClass => "time_class",
        BreakdownKind::Color => "side",
        BreakdownKind::Termination => "termination",
        BreakdownKind::Weekday => "weekday",
        BreakdownKind::OpponentStrength => "opponent_strength",
        BreakdownKind::Length => "length",
    };

    let mut rows = Vec::new();
    if let Some(map) = stats["groups"][group_key].as_object() {
        for (raw_key, val) in map {
            let g = AccGroup::from_json(val);
            if g.games == 0 {
                continue;
            }
            let label = match breakdown {
                BreakdownKind::Weekday => weekday_label(raw_key).to_string(),
                BreakdownKind::TimeClass | BreakdownKind::Color | BreakdownKind::Termination => {
                    title_case(raw_key)
                }
                BreakdownKind::OpponentStrength | BreakdownKind::Length => raw_key.clone(),
            };
            rows.push((
                raw_key.clone(),
                BreakdownRow {
                    key: raw_key.clone(),
                    label,
                    games: g.games,
                    wins: g.wins,
                    draws: g.draws,
                    losses: g.losses,
                    accuracy: g.avg_accuracy(),
                },
            ));
        }
    }

    match breakdown {
        BreakdownKind::Weekday => rows.sort_by_key(|(k, _)| match k.as_str() {
            "1" => 0,
            "2" => 1,
            "3" => 2,
            "4" => 3,
            "5" => 4,
            "6" => 5,
            "0" => 6,
            _ => 7,
        }),
        BreakdownKind::OpponentStrength => rows.sort_by_key(|(k, _)| match k.as_str() {
            "Over 200 lower" => 0,
            "51–200 lower" => 1,
            "Within 50" => 2,
            "51–200 higher" => 3,
            "Over 200 higher" => 4,
            _ => 5,
        }),
        BreakdownKind::Length => rows.sort_by_key(|(k, _)| match k.as_str() {
            "1–20 moves" => 0,
            "21–40 moves" => 1,
            "41–60 moves" => 2,
            "61+ moves" => 3,
            _ => 4,
        }),
        _ => rows.sort_by(|a, b| b.1.games.cmp(&a.1.games).then(a.1.label.cmp(&b.1.label))),
    }

    (kpi, series, rows.into_iter().map(|(_, r)| r).collect())
}

/// Projects `opening_sides` from `chesscom::statistics` into sorted White/Black rows,
/// optionally grouping sub-variations by canonical family (`chess_core::openings::family`).
pub fn parse_opening_rows(
    stats: &Json,
    group_by_family: bool,
    min_games: u64,
    sort: OpeningSort,
    descending: bool,
    search: &str,
) -> Vec<OpeningRow> {
    let needle = search.trim().to_lowercase();
    type EcoSpan = (String, String);
    let mut merged: BTreeMap<(String, String), (AccGroup, Option<EcoSpan>)> = BTreeMap::new();
    if let Some(sides) = stats["opening_sides"].as_object() {
        for (side, map_val) in sides {
            let Some(map) = map_val.as_object() else {
                continue;
            };
            let eco_map = stats["opening_ecos"][side].as_object();
            for (raw_name, val) in map {
                let name = if group_by_family {
                    openings::family(raw_name)
                } else if raw_name.trim().is_empty() {
                    "Unclassified opening".into()
                } else {
                    raw_name.clone()
                };
                let g = AccGroup::from_json(val);
                let eco_pair = eco_map
                    .and_then(|em| em.get(raw_name))
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        let a = arr.first()?.as_str()?.trim();
                        let b = arr.get(1)?.as_str()?.trim();
                        (!a.is_empty() && !b.is_empty()).then(|| (a.to_string(), b.to_string()))
                    })
                    .or_else(|| {
                        let first = raw_name.split_whitespace().next()?;
                        (first.len() == 3
                            && first.as_bytes()[0].is_ascii_uppercase()
                            && first.as_bytes()[1].is_ascii_digit()
                            && first.as_bytes()[2].is_ascii_digit())
                        .then(|| (first.to_string(), first.to_string()))
                    });
                let entry = merged.entry((side.clone(), name)).or_default();
                entry.0.merge(&g);
                if let Some((lo, hi)) = eco_pair {
                    match &mut entry.1 {
                        Some((cur_lo, cur_hi)) => {
                            if lo < *cur_lo {
                                *cur_lo = lo;
                            }
                            if hi > *cur_hi {
                                *cur_hi = hi;
                            }
                        }
                        None => entry.1 = Some((lo, hi)),
                    }
                }
            }
        }
    }

    let mut out: Vec<OpeningRow> = merged
        .into_iter()
        .filter(|((_, name), (g, _))| {
            g.games >= min_games.max(1)
                && (needle.is_empty() || name.to_lowercase().contains(&needle))
        })
        .map(|((side, name), (g, ecos))| {
            let (eco_from, eco_to) = match ecos {
                Some((a, b)) => (Some(a), Some(b)),
                None => (None, None),
            };
            OpeningRow {
                side,
                name,
                eco_from,
                eco_to,
                games: g.games,
                wins: g.wins,
                draws: g.draws,
                losses: g.losses,
                accuracy: g.avg_accuracy(),
                score_pct: score_percent(g.wins, g.draws, g.games),
            }
        })
        .collect();

    out.sort_by(|a, b| {
        let ord = match sort {
            OpeningSort::Games => a.games.cmp(&b.games).then(a.name.cmp(&b.name)),
            OpeningSort::Score => a
                .score_pct
                .total_cmp(&b.score_pct)
                .then(a.games.cmp(&b.games)),
            OpeningSort::Accuracy => a
                .accuracy
                .unwrap_or(-1.0)
                .total_cmp(&b.accuracy.unwrap_or(-1.0))
                .then(a.games.cmp(&b.games)),
            OpeningSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        if descending { ord.reverse() } else { ord }
    });
    out
}

/// Summary row returned by `scouting::list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoutListItem {
    pub id: i64,
    pub created: i64,
    pub username: String,
    pub games: i64,
    pub analyzed: i64,
    pub status: String,
    pub time_class: Option<String>,
    pub time_classes: Vec<String>,
    pub side: Option<String>,
    pub wins: i64,
    pub draws: i64,
    pub losses: i64,
}

impl ScoutListItem {
    pub fn dropdown_label(&self) -> String {
        let date = format_unix_date(self.created);
        let speed_label = if !self.time_classes.is_empty() {
            Some(
                self.time_classes
                    .iter()
                    .map(|t| title_case(t))
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        } else {
            self.time_class.as_deref().map(title_case)
        };
        let scope = match (speed_label.as_deref(), &self.side) {
            (Some(t), Some(s)) => format!(" · {t} · {}", title_case(s)),
            (Some(t), None) => format!(" · {t}"),
            (None, Some(s)) => format!(" · {}", title_case(s)),
            (None, None) => String::new(),
        };
        format!("{date}{scope} ({}/{} reviewed)", self.analyzed, self.games)
    }
}

pub fn parse_scout_list(val: &Json) -> Vec<ScoutListItem> {
    val["reports"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|r| {
                    let time_classes = r["time_classes"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(ScoutListItem {
                        id: r["id"].as_i64()?,
                        created: r["created"].as_i64().unwrap_or(0),
                        username: r["username"].as_str().unwrap_or("").to_string(),
                        games: r["games"].as_i64().unwrap_or(0),
                        analyzed: r["analyzed"].as_i64().unwrap_or(0),
                        status: r["status"].as_str().unwrap_or("ready").to_string(),
                        time_class: r["time_class"].as_str().map(String::from),
                        time_classes,
                        side: r["side"].as_str().map(String::from),
                        wins: r["wins"].as_i64().unwrap_or(0),
                        draws: r["draws"].as_i64().unwrap_or(0),
                        losses: r["losses"].as_i64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeawayTone {
    Strength,
    Leak,
    Neutral,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoutTakeaway {
    pub tone: TakeawayTone,
    pub badge: &'static str,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScoutMoment {
    pub game_id: i64,
    pub node: usize,
    pub side: String,
    pub opponent: String,
    pub played: String,
    pub best: String,
    pub label: String,
    pub loss_cp: Option<i64>,
}

/// Builds concise strength/leak lead cards from a saved `scouting` report JSON.
pub fn parse_scout_takeaways(report: &Json) -> Vec<ScoutTakeaway> {
    let s = &report["summary"];
    let games = s["games"].as_i64().unwrap_or(0);
    let analyzed = s["analyzed"].as_i64().unwrap_or(0);
    let mut out = Vec::new();

    if games == 0 {
        return out;
    }

    if analyzed == 0 {
        out.push(ScoutTakeaway {
            tone: TakeawayTone::Neutral,
            badge: "Ready",
            title: format!("{games} games frozen in snapshot"),
            detail: "Run Stockfish analysis on this snapshot to compute opening exits, conversion, recovery, and critical moments.".into(),
        });
        return out;
    }

    let opening_compared = s["opening_compared"].as_i64().unwrap_or(0);
    let opening_loss = s["opening_loss"].as_i64().unwrap_or(0);
    if opening_compared >= 10 {
        let avg = opening_loss as f64 / opening_compared as f64;
        if avg <= 28.0 {
            out.push(ScoutTakeaway {
                tone: TakeawayTone::Strength,
                badge: "Strength",
                title: format!("Solid openings ({avg:.0} avg cp loss)"),
                detail: format!("Measured across {opening_compared} compared opening moves."),
            });
        } else if avg >= 55.0 {
            out.push(ScoutTakeaway {
                tone: TakeawayTone::Leak,
                badge: "Leak",
                title: format!("Early inaccuracies ({avg:.0} avg cp loss)"),
                detail: format!("Across {opening_compared} opening moves — check Recurring Mistakes in Insights."),
            });
        }
    }

    let advantages = s["advantages"].as_i64().unwrap_or(0);
    let converted = s["converted"].as_i64().unwrap_or(0);
    if advantages >= 3 {
        let pct = (converted as f64 * 100.0) / advantages as f64;
        let (tone, badge, verb) = if pct >= 70.0 {
            (TakeawayTone::Strength, "Strength", "Strong conversion")
        } else if pct < 50.0 {
            (TakeawayTone::Leak, "Leak", "Leaking winning positions")
        } else {
            (TakeawayTone::Neutral, "Conversion", "Steady conversion")
        };
        out.push(ScoutTakeaway {
            tone,
            badge,
            title: format!("{verb} ({converted}/{advantages} · {pct:.0}%)"),
            detail: "Winning positions reached after the opening converted into full points."
                .into(),
        });
    }

    let disadvantages = s["disadvantages"].as_i64().unwrap_or(0);
    let recovered = s["recovered"].as_i64().unwrap_or(0);
    if disadvantages >= 3 {
        let pct = (recovered as f64 * 100.0) / disadvantages as f64;
        if pct >= 35.0 {
            out.push(ScoutTakeaway {
                tone: TakeawayTone::Strength,
                badge: "Resilience",
                title: format!(
                    "Resourceful defence ({recovered}/{disadvantages} saved · {pct:.0}%)"
                ),
                detail: "Saved a draw or win after falling into a difficult position.".into(),
            });
        }
    }

    let costly = s["costly"].as_i64().unwrap_or(0);
    let mate_errors = s["mate_errors"].as_i64().unwrap_or(0);
    let per_game = costly as f64 / analyzed.max(1) as f64;
    if costly > 0 {
        let (tone, badge) = if per_game >= 1.5 || mate_errors >= 3 {
            (TakeawayTone::Leak, "Focus")
        } else {
            (TakeawayTone::Neutral, "Blunders")
        };
        out.push(ScoutTakeaway {
            tone,
            badge,
            title: format!("{costly} costly errors ({per_game:.1}/game)"),
            detail: if mate_errors > 0 {
                format!("Includes {mate_errors} missed or allowed forced mates across {analyzed} reviewed games.")
            } else {
                format!("Moves losing ≥ 2.0 pawns across {analyzed} reviewed games.")
            },
        });
    }

    let clk_rec = s["clock_recorded"].as_i64().unwrap_or(0);
    let clk_press = s["clock_pressure"].as_i64().unwrap_or(0);
    let timeouts = s["timeouts"].as_i64().unwrap_or(0);
    if clk_rec >= 3 && (clk_press * 3 >= clk_rec || timeouts >= 2) {
        out.push(ScoutTakeaway {
            tone: TakeawayTone::Leak,
            badge: "Clock",
            title: format!("Time trouble in {clk_press}/{clk_rec} games"),
            detail: if timeouts > 0 {
                format!("{timeouts} losses on time inside this snapshot.")
            } else {
                "Frequently dropped into low-clock moves — watch early calculation time.".into()
            },
        });
    }

    let endgames = s["endgames"].as_i64().unwrap_or(0);
    let eg_wins = s["endgame_wins"].as_i64().unwrap_or(0);
    let eg_draws = s["endgame_draws"].as_i64().unwrap_or(0);
    if endgames >= 3 {
        let score = score_percent(
            eg_wins.max(0) as u64,
            eg_draws.max(0) as u64,
            endgames as u64,
        );
        out.push(ScoutTakeaway {
            tone: if score >= 60.0 {
                TakeawayTone::Strength
            } else if score < 40.0 {
                TakeawayTone::Leak
            } else {
                TakeawayTone::Neutral
            },
            badge: "Endgames",
            title: format!("{score:.0}% endgame score ({endgames} games)"),
            detail: format!("{eg_wins} won · {eg_draws} drawn when games reached the endgame."),
        });
    }

    out.truncate(4);
    out
}

pub fn parse_scout_moments(report: &Json) -> Vec<ScoutMoment> {
    report["summary"]["moments"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    Some(ScoutMoment {
                        game_id: m["game"].as_i64()?,
                        node: m["node"].as_u64()? as usize,
                        side: m["side"].as_str().unwrap_or("white").to_string(),
                        opponent: m["opponent"].as_str().unwrap_or("Opponent").to_string(),
                        played: m["played"].as_str().unwrap_or("").to_string(),
                        best: m["best"].as_str().unwrap_or("").to_string(),
                        label: m["label"].as_str().unwrap_or("Costly move").to_string(),
                        loss_cp: m["loss_cp"].as_i64(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Formats a UTC Unix timestamp (seconds) as `YYYY-MM-DD`.
pub fn format_unix_date(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Parses `YYYY-MM-DD` (or `YYYY.MM.DD` / `YYYY-MM` / `YYYY`) to start-of-day UTC seconds.
pub fn parse_date_start_utc(raw: &str) -> Option<i64> {
    let (y, m, d) = parse_ymd(raw, false)?;
    Some(days_from_civil(y, m, d) * 86_400)
}

/// Parses `YYYY-MM-DD` (or `YYYY.MM.DD` / `YYYY-MM` / `YYYY`) to exclusive end UTC seconds.
pub fn parse_date_end_exclusive_utc(raw: &str) -> Option<i64> {
    let (y, m, d) = parse_ymd(raw, true)?;
    Some((days_from_civil(y, m, d) + 1) * 86_400)
}

fn parse_ymd(raw: &str, end_of_span: bool) -> Option<(i64, u32, u32)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(['-', '.']).collect();
    let y: i64 = parts.first()?.parse().ok()?;
    if !(1900..=2200).contains(&y) {
        return None;
    }
    let m: u32 = match parts.get(1) {
        Some(ms) if !ms.is_empty() => ms.parse().ok()?,
        _ => {
            if end_of_span {
                12
            } else {
                1
            }
        }
    };
    if !(1..=12).contains(&m) {
        return None;
    }
    let max_d = days_in_month(y, m);
    let d: u32 = match parts.get(2) {
        Some(ds) if !ds.is_empty() => ds.parse().ok()?,
        _ => {
            if end_of_span {
                max_d
            } else {
                1
            }
        }
    };
    if d < 1 || d > max_d {
        return None;
    }
    Some((y, m, d))
}

fn days_in_month(y: i64, m: u32) -> u32 {
    let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

// Howard Hinnant's civil calendar conversions (exact across proleptic Gregorian range).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m_adj = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * m_adj + 2) / 5 + u64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

fn short_month(ym: &str) -> String {
    if let Some((y, m)) = ym.split_once('-') {
        let mon = match m {
            "01" => "Jan",
            "02" => "Feb",
            "03" => "Mar",
            "04" => "Apr",
            "05" => "May",
            "06" => "Jun",
            "07" => "Jul",
            "08" => "Aug",
            "09" => "Sep",
            "10" => "Oct",
            "11" => "Nov",
            "12" => "Dec",
            _ => return ym.to_string(),
        };
        let yy = y.get(2..4).unwrap_or(y);
        return format!("{mon} '{yy}");
    }
    ym.to_string()
}

fn weekday_label(code: &str) -> &'static str {
    match code {
        "0" => "Sunday",
        "1" => "Monday",
        "2" => "Tuesday",
        "3" => "Wednesday",
        "4" => "Thursday",
        "5" => "Friday",
        "6" => "Saturday",
        _ => "Unknown",
    }
}

pub fn title_case(s: &str) -> String {
    let cleaned = s.replace('_', " ");
    let mut chars = cleaned.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filter_chips_roundtrip_and_store_filter_conversion() {
        let mut f = GameFilterState {
            database: Some("Chess.com · alice".into()),
            time_categories: vec!["rapid".into()],
            side: Some("white".into()),
            eco_from: "b20".into(),
            eco_to: "b99".into(),
            min_elo: Some(1500),
            min_moves: Some(20),
            max_moves: Some(50),
            rated: Some(true),
            ..Default::default()
        };
        assert_eq!(f.advanced_count(), 4);
        assert_eq!(f.active_chips().len(), 6);
        assert_eq!(f.speeds_button_label(), "Rapid");

        let sf = f.to_store_filters(Some(7), 50).unwrap();
        assert_eq!(sf.chesscom_account, Some(7));
        assert_eq!(sf.color.as_deref(), Some("white"));
        assert_eq!(sf.time_category.as_deref(), Some("rapid"));
        assert!(sf.time_categories.is_empty());
        assert_eq!(sf.eco_from.as_deref(), Some("B20"));
        assert_eq!(sf.min_plies, Some(39));
        assert_eq!(sf.max_plies, Some(100));
        assert_eq!(sf.offset, 50);

        // Multi-select speeds maintain canonical order, individual chips, and multi-speed filters.
        f.toggle_speed("classical", true);
        assert_eq!(f.time_categories, vec!["classical", "rapid"]);
        assert_eq!(f.speeds_button_label(), "Classical, Rapid");
        let sf_multi = f.to_store_filters(Some(7), 0).unwrap();
        assert_eq!(sf_multi.time_category, None);
        assert_eq!(sf_multi.time_categories, vec!["classical", "rapid"]);
        let st_multi = f.to_stats_filter(7);
        assert_eq!(st_multi.time_class, None);
        assert_eq!(st_multi.time_classes, vec!["daily", "rapid"]);

        f.toggle_speed("blitz", true);
        assert_eq!(f.speeds_button_label(), "3 speeds");
        f.remove_chip(FilterChipKey::Speed("rapid".into()));
        assert_eq!(f.time_categories, vec!["classical", "blitz"]);
        assert_eq!(f.speeds_button_label(), "Classical, Blitz");

        // Free-text search preserves `chesscom_account` and user side while setting `query`.
        f.search_query = "bob".into();
        let sf2 = f.to_store_filters(Some(7), 0).unwrap();
        assert_eq!(sf2.chesscom_account, Some(7));
        assert_eq!(sf2.color.as_deref(), Some("white"));
        assert_eq!(sf2.player, None);
        assert_eq!(sf2.query.as_deref(), Some("bob"));

        f.remove_chip(FilterChipKey::Eco);
        assert!(f.eco_from.is_empty() && f.eco_to.is_empty());
        f.clear_all();
        assert!(f.active_chips().is_empty());
        assert_eq!(f.speeds_button_label(), "All speeds");
    }

    #[test]
    fn batch_selection_caps_at_ten_games() {
        let mut st = GamesState::default();
        for id in 1..=10 {
            assert!(st.toggle_selected(id));
        }
        assert!(!st.toggle_selected(11));
        assert_eq!(st.selected_ids.len(), 10);
        assert!(st.toggle_selected(5));
        assert!(st.toggle_selected(11));
        assert_eq!(st.selected_ids.len(), 10);
    }

    #[test]
    fn parses_overview_openings_and_weekday_order() {
        let stats = json!({
            "total": { "games": 10, "wins": 6, "draws": 2, "losses": 2, "accuracy_sum": 820.0, "accuracy_games": 10 },
            "mean_cp_loss": 34.5,
            "analyzed_games": 8,
            "longest_win_streak": 4,
            "average_moves": 36.2,
            "average_opponent": 1610.0,
            "groups": {
                "months": {
                    "2026-01 · rapid": { "games": 4, "wins": 2, "draws": 1, "losses": 1, "accuracy_sum": 320.0, "accuracy_games": 4, "rating": 1580 },
                    "2026-02 · rapid": { "games": 6, "wins": 4, "draws": 1, "losses": 1, "accuracy_sum": 500.0, "accuracy_games": 6, "rating": 1640 }
                },
                "weekday": {
                    "0": { "games": 3, "wins": 1, "draws": 1, "losses": 1, "accuracy_sum": 0.0, "accuracy_games": 0 },
                    "1": { "games": 2, "wins": 2, "draws": 0, "losses": 0, "accuracy_sum": 0.0, "accuracy_games": 0 }
                }
            },
            "opening_sides": {
                "white": {
                    "Italian Game: Giuoco Piano": { "games": 3, "wins": 2, "draws": 1, "losses": 0, "accuracy_sum": 255.0, "accuracy_games": 3 },
                    "Italian Game: Two Knights Defense": { "games": 2, "wins": 1, "draws": 0, "losses": 1, "accuracy_sum": 155.0, "accuracy_games": 2 }
                }
            }
        });
        let (kpi, rating, weekdays) =
            parse_overview_stats(&stats, OverviewChartMode::Rating, BreakdownKind::Weekday);
        assert_eq!(kpi.games, 10);
        assert!((kpi.score_pct - 70.0).abs() < 0.01);
        assert_eq!(kpi.latest_rating, Some(1640));
        assert_eq!(kpi.rating_delta, Some(60));
        assert_eq!(rating.len(), 2);
        assert_eq!(weekdays[0].label, "Monday");
        assert_eq!(weekdays[1].label, "Sunday");

        let grouped = parse_opening_rows(&stats, true, 1, OpeningSort::Games, true, "");
        assert_eq!(grouped.len(), 1);
        assert_eq!(grouped[0].games, 5);
        assert!((grouped[0].accuracy.unwrap() - 82.0).abs() < 0.01);

        let exact = parse_opening_rows(&stats, false, 3, OpeningSort::Games, true, "");
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].games, 3);
    }

    #[test]
    fn date_roundtrip_and_scout_takeaways() {
        let ts = parse_date_start_utc("2026-12-07").unwrap();
        assert_eq!(format_unix_date(ts), "2026-12-07");
        let end = parse_date_end_exclusive_utc("2026-12-07").unwrap();
        assert_eq!(end - ts, 86_400);

        let (f7, t7) = DateRangePreset::Days7.range_utc(ts);
        assert_eq!((f7.as_str(), t7.as_str()), ("2026-12-01", ""));
        assert_eq!(
            DateRangePreset::detect(&f7, &t7, ts),
            Some(DateRangePreset::Days7)
        );
        assert_eq!(
            DateRangePreset::detect("2026-01-01", "", ts),
            Some(DateRangePreset::Ytd)
        );
        assert_eq!(
            DateRangePreset::detect("", "", ts),
            Some(DateRangePreset::All)
        );
        assert_eq!(
            DateRangePreset::detect("2026-05-01", "2026-06-01", ts),
            None
        );

        let gf = GameFilterState {
            database: Some("Test".into()),
            date_from: "2026-11-01".into(),
            date_to: "2026-12-07".into(),
            ..Default::default()
        };
        let sf = gf.to_store_filters(None, 0).unwrap();
        assert_eq!(sf.date_from.as_deref(), Some("2026.11.01"));
        assert_eq!(sf.date_to.as_deref(), Some("2026.12.07"));

        let report = json!({
            "summary": {
                "games": 12,
                "analyzed": 12,
                "opening_compared": 80,
                "opening_loss": 1600,
                "advantages": 6,
                "converted": 5,
                "costly": 20,
                "mate_errors": 1,
                "clock_recorded": 10,
                "clock_pressure": 4,
                "timeouts": 2,
                "endgames": 5,
                "endgame_wins": 4,
                "endgame_draws": 0
            }
        });
        let cards = parse_scout_takeaways(&report);
        assert_eq!(cards.len(), 4);
        assert_eq!(cards[0].tone, TakeawayTone::Strength);
    }

    #[test]
    fn breakdown_row_drilldown_maps_supported_kinds() {
        let mk = |key: &str| BreakdownRow {
            key: key.into(),
            label: key.into(),
            games: 5,
            wins: 3,
            draws: 1,
            losses: 1,
            accuracy: None,
        };
        assert_eq!(
            mk("rapid").drilldown(BreakdownKind::TimeClass),
            Some(BreakdownDrilldown::TimeClass("rapid".into()))
        );
        assert_eq!(
            mk("black").drilldown(BreakdownKind::Color),
            Some(BreakdownDrilldown::Side("black".into()))
        );
        assert_eq!(
            mk("21–40 moves").drilldown(BreakdownKind::Length),
            Some(BreakdownDrilldown::MoveRange {
                min: Some(21),
                max: Some(40)
            })
        );
        assert_eq!(
            mk("61+ moves").drilldown(BreakdownKind::Length),
            Some(BreakdownDrilldown::MoveRange {
                min: Some(61),
                max: None
            })
        );
        assert_eq!(mk("checkmate").drilldown(BreakdownKind::Termination), None);
        assert_eq!(mk("1").drilldown(BreakdownKind::Weekday), None);
        assert_eq!(
            mk("Within 50").drilldown(BreakdownKind::OpponentStrength),
            None
        );
    }
}
