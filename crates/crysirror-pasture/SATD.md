# Pasture self-admitted technical debt

## SATD-pasture-save-import (resolved 2026-12-12)

Closed in `04.4`: [`src/save.rs`](src/save.rs) now names and bounds all 30
spans of the native `0xC18`-byte slot record (`SLOT_SPANS`, `0x000..0xC18`)
and all 31 spans of each 160-byte patient record (`RECORD_SPANS`,
`0x00..0xA0`) with `established: true`, backed by `.text` disassembly of the
implemented title archive (`game.exe`). `SlotRecordData` and
`OriginalSaveDat::{decode_slot, encode_slot, restore_game_state,
load_into_game_state, export_game_state}` provide lossless bidirectional
round-trip mapping between native `save.dat` slots and [`GameState`](src/rules.rs)
while preserving the three zero-reference reserved holes (`+0x014..+0x018`,
`+0x038..+0x03C`, `+0x078..+0x088`) and all other slots verbatim, verified by
[`tests/save.rs`](tests/save.rs).

## SATD-pasture-examination-flow (resolved 2026-12-12)

Closed in `04.2`: `src/examination.rs` implements the five-screen examination
flow (`0xc060`/`0xed70`, `0xc940`/`0xfee0`, `0xd050`/`0x10f10`,
`0xd480`/`0x118c0`, `0xd230`/`0x11430`), result computation (`0xc88b`–`0xc8d2`),
outcome cues (`0x422b10`), and patient duty-word writeback (`0x46162`–`0x4616b`,
`patient::HEAD`), alongside `patient-records` (`0x27ce8`/`0x29480`) and
`choice-menus` (`0x387de`) flipped to `Status::Implemented` in `src/rules.rs`
and covered by `tests/examination.rs` and `tests/rules.rs`.

## SATD-pasture-dialogue-residual

**Scope and current location.** The residual of the `dialogue-sequencing`
behaviour row ([`src/rules.rs`](src/rules.rs), anchored at `0x315a0`), now that
the row is `Status::Implemented` with the decoded scheduler table
([`src/schedule.rs`](src/schedule.rs)) and the measured line loop
([`src/story.rs`](src/story.rs)): the 193 scheduler rows whose case bodies
branch on game state (122 guarded + 2 computed-page rows in the presentation
spine, 54 guarded + 1 register-write row in the tail spine), the story body's
per-record command state machine at `0x36bd0` (kinds
2/3/4/`0x0a`/`0x0b`/`0x0c`/`0x0d`/`0x11`/`0x14`, including its page-special
argument rewrites and the `0x47c290`/`0x47c2f4` tables), and the per-scene
bodies `0x42c9f`, `0x10000a`, `0x1baa0`, `0xf1bd` and `0x421d5`. Each fails by
name with its case/body or record RVA; nothing is skipped or stood in.

**Remaining work.** Decode the guarded case bodies (fixed-count loops over
effect arrays and record-relative writes are the two measured shapes), the
command kinds' state machine and its page-special arms, and the per-scene
bodies. Wire the script-state word `0xC4BDF58` and the bar gate `0xC4BDF78`
as live state, then delete the 08.16 delivery bridge (README).

**Picture surface (closed 2026-12-11).** The question the device acceptance
raised — whether a story frame's black background hides a missing draw — is
answered by the record census of the native inventory
(§16): the pages the intro/prologue walk plays carry text, speaker, choice,
marker and boundary records only (20 records on the four script pages, 15 on
the rest screen's page and 20 across its two info pages), no arm of the state
machine binds a `pic\*.tad` picture, the effect arm's object `0xc4bebac` is
drawn with coloured quads and text (`0x42d2d0`), and a frame starts from the
black clear `0x477780` = (0,0,0,1) at `0x425dce`/`0x425de3`. The port
therefore draws no story background, and drawing one would invent a picture
the copy does not carry. The arms themselves stay the named `Open` below;
`story::KIND_ARMS` records each with its RVA so a record the rebuild refuses
names the arm that consumes it.

**Closure evidence.** The scheduler census in
[`docs/native-api/pasture.md`](../../docs/native-api/pasture.md) §13 shows no
row without either an applied operation list or a named failure; every
command kind either consumes records with a decoded target word or fails by
name at its record RVA; a full story playthrough walks consecutive scenes
through the shared text service (the gated
`prison_dialogue_sequencing_runs_a_real_story_sequence` test is the first).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-10 | 08.22 batch: the row flips to `Implemented` with the 263-key scheduler census, the reveal/confirm/tick line loop and the choice capture; the residual is this entry. | The three groups above and the two gate words. |
| 2026-12-11 | 08.23: the record census (4,041 records over the 263 page keys, native inventory §16) closes the picture surface: the played pages carry kinds `0`/`1`/`6..=9`/`0x0a`/`0x0c`/`0x10`/`0x16`, no arm binds a picture, and the story frame is the black clear plus quads and text. `story::KIND_ARMS` carries every arm RVA and the page rebuild names it; the gated `pasture_story_scene_draws_no_picture_on_the_played_pages` test pins the census. | The command/effect arms and the five scene bodies. |
