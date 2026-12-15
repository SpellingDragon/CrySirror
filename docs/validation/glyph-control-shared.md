# Shared Text Layout Control-Character Filtering (2026-12-15)

## Scope & Rationale (ADR-3)

In M1 (`09.3`, commit `d4a45405`), `crysirror-krkr` and `crysirror-willplus` stripped non-layout control characters before submitting `Paint::GlyphRun` to `crysirror-scene`, because `Paint::GlyphRun::validate` (`crates/crysirror-scene/src/layer.rs`) rejects any `PositionedGlyph` where `glyph.character.is_control()` with `"invalid positioned glyph"`.

Non-M1 engines with unlocalized or raw native scripts can feed control characters into the shared `crysirror-text` layout and positioning entry points (`TextSystem::position_simple`, `TextSystem::measure_simple`, `TextSystem::positioned`, `TextSystem::layout_glyphs`, `TextSystem::rasterize`, and `TextService::layout`). Filtering those characters inside `crates/crysirror-text/src/lib.rs` (matching `layout_rich`'s existing `ignorably_missing` skip in `crates/crysirror-text/src/layout.rs`) rather than patching each engine adapter individually:

- Prevents non-layout control scalars (`U+0000..=U+0008`, `U+000B..=U+000C`, `U+000E..=U+001F`, `U+007F`, `U+0080..=U+009F`) from emitting `.notdef` advances or control `SimpleTextPlacement` / `PositionedGlyph` entries across both outline (`ab_glyph`) and precomputed (`PrecomputedFont`) font paths.
- Preserves `\r`, `\n` (line breaks in `positioned`/`layout_glyphs`/`rasterize`, and single-line rejection in `measure_simple`/`position_simple`) and `\t` (4-space advance without emitting a glyph).
- Retains the scene-layer safety boundary: `Paint::GlyphRun::validate` in `crates/crysirror-scene/src/layer.rs` still rejects any `PositionedGlyph` carrying a control character with `"invalid positioned glyph"`.

Note: Engine adapters that assemble `Paint::GlyphRun` directly without `TextSystem` positioning/layout remain guarded at submission by `Paint::GlyphRun::validate`.

## Implementation

- `crates/crysirror-text/src/lib.rs`:
  - Added `is_non_layout_control`, `strip_non_layout_controls`, and `filtered_run`.
  - Updated `TextSystem::measure_simple`, `TextSystem::position_simple`, `TextSystem::positioned`, `TextSystem::layout_glyphs`, and `TextSystem::rasterize` to skip non-layout control characters uniformly on both outline and precomputed faces.
- `crates/crysirror-scene/src/layer.rs`:
  - Preserved `!glyph.character.is_control()` validation in `Paint::GlyphRun::validate` (`"invalid positioned glyph"`).
  - Added `layer::glyph_control_tests::glyph_run_validate_still_rejects_control_characters` unit test.
- `crates/crysirror-text/tests/glyph_control.rs`:
  - Added synthetic in-memory SFNT outline font and TVP precomputed TFT font tests covering `position_simple`, `measure_simple`, `layout_glyphs`, `TextService::layout`, `rasterize`, `ink_bounds_simple`, and `layout_rich`.

## Compilation & Verification

All commands executed from `/private/tmp/wt-m2-eng` on 2026-12-15 (`rustc 1.100.1`):

- `cargo test --release -p crysirror-text --test glyph_control` -> exit `0` (`3 passed; 0 failed; 0 ignored`)
- `cargo test --release -p crysirror-text` -> exit `0` (`lib`: `106 passed; 0 failed; 8 ignored`, `advanced_fonts`: `0 passed; 0 failed; 2 ignored`, `byte_format`: `2 passed; 0 failed`, `font_retention`: `4 passed; 0 failed`, `glyph_control`: `3 passed; 0 failed`, `webfont`: `1 passed; 0 failed`)
- `cargo test --release -p crysirror-scene --lib` -> exit `0` (`112 passed; 0 failed`, including `layer::glyph_control_tests::glyph_run_validate_still_rejects_control_characters`)
- `cargo test --release -p crysirror-scene --test glyph_runs --test glyph_reveal_wire --test text_fields` -> exit `0` (`glyph_runs`: `7 passed`, `glyph_reveal_wire`: `2 passed`, `text_fields`: `5 passed`)
- `cargo check --release -p crysirror-text -p crysirror-scene --all-targets` -> exit `0`

Cross-repo gate from `/Users/pengweiye/Documents/codes/game-pc2and`:

- `CRYSIRROR_SOURCE=/private/tmp/wt-m2-eng python3 -m unittest tests.test_open_census_glyph.TestOpenCensusGlyph.test_shared_glyph_filter_covers_non_m1_engines tests.test_open_census_glyph.TestOpenCensusGlyph.test_shared_glyph_filter_rejects_control_glyph -v` -> exit `0` (`2` tests `ok`)
