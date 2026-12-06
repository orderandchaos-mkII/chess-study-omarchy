// Standalone standard-library test entry point, usable before fetching GUI deps:
// rustc --edition=2024 --test crates/chess-core/tests/domain.rs -o target/domain-tests
#[path = "../src/repertoire.rs"]
mod repertoire;
#[path = "../src/training.rs"]
mod training;
