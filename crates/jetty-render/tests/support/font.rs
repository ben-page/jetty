//! The font bundled for tests (`testdata/fonts/`, ADR-0024), shared by the GPU tests
//! (`tests/gpu_smoke.rs`) and the CPU bench (`benches/build_row.rs`, which pulls this file in
//! with `#[path]`), so neither reads a system font.

use cosmic_text::fontdb;

/// The family of the font bundled for tests.
pub const TEST_FAMILY: &str = "Liberation Mono";

/// The font bundled for tests, as its file's bytes.
const TEST_FONT: &[u8] = include_bytes!("../../testdata/fonts/LiberationMono-Regular.ttf");

/// A font database holding only the font bundled for tests.
pub fn test_font_db() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_font_data(TEST_FONT.to_vec());
    db
}
