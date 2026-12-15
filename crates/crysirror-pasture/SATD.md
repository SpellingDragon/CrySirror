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

## SATD-pasture-dialogue-residual (resolved 2026-12-12)

Closed in `04.3`:

- **Guarded & computed scheduler rows (`0x315a0`).** [`src/schedule.rs`](src/schedule.rs)
  evaluates all 263 keys in `schedule::ROWS` (196 presentation + 67 tail, `open: None`
  on every row) via `SchedState` and `evaluate_rows`/`evaluate_ops` across `Op::Branch`,
  patient/room/global stores, `0x407b50` stat mutations, `0x4076f0` clears, `.rdata`
  indexed lookups, and deterministic PRNG branches (`0x487d40`, `0x48b928`, etc.).
  [`PageScheduler::dispatch`](src/story.rs) and `dispatch_with_state` evaluate the live
  scheduler rows instead of returning `Open:` on `Guarded`/`ComputedPage` rows while
  preserving explicit errors for keys outside `schedule::ROWS`.
- **Story command state machine (`0x36bd0`–`0x39130`) & five scene bodies.**
  [`src/story.rs`](src/story.rs) decodes and executes record kinds
  `2`/`3`/`4`/`0x0a`/`0x0b`/`0x0c`/`0x0d`/`0x10`/`0x11`/`0x14`, page-special rewrites
  and `0x47c288`/`0x47c290`/`0x47c2f4` lookups via `ScriptObjState` and
  `execute_record_step`, and routes the five scene RVAs (`0x42c9f`, `0x10000a`, `0x1baa0`,
  `0xf1bd`, `0x421d5`) through `resolve_scene`/`open_scene` -> `SceneBody`. Unknown
  record kinds (`0x0e`/`0x0f`/`0xfe`/`0x2a`, etc.) still fail explicitly.
- **Live gate words & bar routing.** [`src/adapter.rs`](src/adapter.rs) tracks campaign
  gate `0xC4BDF78` (`Screens::bar_gate` / `set_bar_gate`) and script state `0xC4BDF58`
  (`Story::script_state()` / `SchedState::script_state`), removes the scripted-page
  command-bar bypass from `draw_hud` and `route_game_ui`, and synchronizes live
  `GameState` day/week/patient records with `PageScheduler`.
- **Verification.** Covered by [`tests/story.rs`](tests/story.rs) and
  [`tests/adapter.rs`](tests/adapter.rs).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-10 | 08.22 batch: the row flips to `Implemented` with the 263-key scheduler census, the reveal/confirm/tick line loop and the choice capture; the residual is this entry. | The three groups above and the two gate words. |
| 2026-12-11 | 08.23: the record census (4,041 records over the 263 page keys, native inventory §16) closes the picture surface: the played pages carry kinds `0`/`1`/`6..=9`/`0x0a`/`0x0c`/`0x10`/`0x16`, no arm binds a picture, and the story frame is the black clear plus quads and text. `story::KIND_ARMS` carries every arm RVA and the page rebuild names it; the gated `pasture_story_scene_draws_no_picture_on_the_played_pages` test pins the census. | The command/effect arms and the five scene bodies. |
| 2026-12-12 | 04.3: decoded all 263 `schedule::ROWS` bodies, implemented `0x36bd0` record kinds `2/3/4/0x0a/0x0b/0x0c/0x0d/0x11/0x14` and `open_scene` scene routing in `src/story.rs`, wired live `0xC4BDF58`/`0xC4BDF78` gating in `src/adapter.rs`, and retired the scripted-page command-bar bypass. | None (`SATD-pasture-dialogue-residual` closed). |

## M2 open-ledger adjudication (2026-12-15)

The 13 `Status::Open` rows of [`rules::BEHAVIOURS`](src/rules.rs) are
source-level labels only; their terminal adjudication lives in
[`open-ledger.tsv`](open-ledger.tsv) and is checked against `BEHAVIOURS` by
[`tests/open_ledger.rs`](tests/open_ledger.rs). Nine rows are `host-substitute`
(the six §4.1 platform rows plus `riff-wav-playback`, `wsprintf-text-draw`,
`fixed-width-wrapping`) and four are `implemented` (`tad-header-tokeniser`,
`tad-segment-upload`, `tad-load-sites`, `utf16-string-pool`). Every SATD entry
above is resolved; no item is left as an unadjudicated `Open`.
