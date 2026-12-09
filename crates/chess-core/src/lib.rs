//! Core chess study library shared by the CLI and GTK 4 / Libadwaita app:
//! chess legality and PGN parsing (`chess`), SQLite storage (`store`), local
//! UCI engine analysis (`engine`), Chess.com sync (`chesscom`), move grading,
//! analytics, repertoire insights (`insights`), opening reference (`openings`),
//! scouting, repertoire practice, master training, and Training Gym.

pub mod analytics;
pub mod chess;
pub mod chesscom;
pub mod engine;
pub mod game_phase;
pub mod gym;
pub mod insights;
pub mod lichess;
pub mod move_classification;
pub mod openings;
pub mod personal_analysis;
pub mod puzzles;
pub mod repertoire;
pub mod review;
pub mod scouting;
pub mod store;
pub mod tactics;
pub mod time_control;
pub mod training;
