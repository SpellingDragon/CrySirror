# Aoi / AGS behavior validation

Engine: Aoi / AGS, ABI profile `aoi-win32-x86-box8`.
Sample: one local retail copy, read-only, never copied into this repository.
The three evidence classes are kept apart on purpose: a green build says nothing
about the game, and a decoded draw says nothing about a playable title.

## 实现

Source implemented in this crate (nothing below is a behavior claim):

- `archive::mount_archives` over the shared `aoi/vfs` reader; `BoxArchive` with
  the XOR-`0x5F` body transform; `Script` splitting `AOIEV8` into code and
  string heap.
- `media::load_image` dispatching to the shared `aoi/iph`/`aoi/agf` decoders;
  `media::open_audio` stripping the 44-byte `AoiOgg` header through the shared
  `aoi/aog` transform.
- `vm::Machine`: all 47 opcodes the retail scripts use, decoded with the census
  operand layout, each carrying its native handler address; 32 dispatch with an
  established effect, 14 are `Open` in the captured form (advance, request in
  `Machine::unmapped()`, warned once per opcode), 1 (`0xe1`) is `Open` and
  refuses by name.
- `syscalls::INVENTORY`: 63 script-reachable `AGS.dll` exports with one status
  each; `adapter::{AoiVm, register}` and the host registration in
  `crysirror-launch`.
- `native::{game_start, boot_title, TitleTask}`: the `GameStart` and `Title`
  native tasks above the scripts; the `Title` task is its four-segment chain
  (scroll `0x409d92`, background `0x409eaf`, assembly `0x409f11`, poll
  `0x40a1a9`), one segment frame per `adapter::AoiVm::step` call after the boot
  script halts.
- 03.12: `adapter::AoiVm::dispatch` implements the native three-frame
  `GameStart` chain (`0x422d0e` reset, `0x422d72` opens `pro.box/pro00.txt`,
  `0x422d62` allocates `Office` — `vm::Machine::{begin_new_game, begin_office,
  office_second}`); `native::OfficeTask` is the 640×480 `ofc_a00.iph` territory
  with the `ofc_b00..b09` panel and the second frame's numeric slot script.
  `0x38`'s absent container is the current script's container (the interpreter
  state block's first `0x18` bytes), and `0xffff0000`-form names resolve through
  the `0x4a` slot table (bound 0..29). The session `Ground` (record table,
  `+0x4704c`/`+0x47298`/`+0x475fc` scalars and the title's `+0x19e`/`+0x1a1`/
  `+0x58`) moved from the `Title` task to `vm::Machine`; snapshot schema
  `AOIVMS8` carries it with the 03.13 message state plus the MessageWnd
  owner frame (`0x31`/`0x33` addresses belong to the producing script frame),
  the 03.15 Office poll and `GameSave` state, the 03.19 save-page/SystemWnd
  state and the 03.20 session history plus `LogWnd`; `AOIVMS7` and older are
  refused by name.
- 03.13: `vm::Machine` implements the message path — `0x30` appends
  `<u>`+line+`</u>` to the buffer, `0x32` stores the speaker and voice, `0x33`
  pushes the restore address and the two tagged values onto the 10-entry
  `interp+0xf0` table, `0x31` allocates `native::MessageTask` (restore address
  `code_base+cursor-1`) and `0x81` copies the 100-byte status message into
  `ui::Ground`. Rows render through the shared text service (`Visual::Text`
  under `SIMPLE_TEXT_LAYOUT`, face `SimHei`), the `0x407dd0` masks
  (`0x1403`/`0x1002`) confirm, and the `0x33` census layout went from
  `[W,V,V]` to `[W,V,V,V]`; `archive::Script::text` decodes GBK.
- `vm::Machine` input block: the host `InputFrame` is pumped per tick into
  `_AgsKeyTrg`/`_AgsKeyCnt`/`_AgsKeyMouseX/Y`, the `+0x14` gate lock swallows
  the whole block (keys 0, pointer -1), and `0x07` is the `_CTaskWait@16`
  per-tick predicate (`v` frames, masks `0x1403`/`0x2000`/`2`).
- `ui::{UiPanel, Ground}`: the title menu's twelve `_MTaskAgsexButtonEntrySp`
  slots and the 500-row record table; `0x70`/`0x71`/`0x77` act on the table and
  fail by name before the title panel is assembled.
- 03.15a: `save::SlotContainer` decodes the `dragon%02d.dat` container (XOR
  `0x94`, 13-byte header, stored form and raw-copy blocks) and encodes the
  `0x400`-block raw fallback; compressed sub-codes and the auxiliary path
  fail by name.
- 03.15b: `native::OfficeTask` builds the `ofc_c00/c02/c03` keys and
  `vm::Machine::office_step` runs the `0x41f8ba` tail once and the
  `0x41fbf9`/`0x41fc80` poll every frame (hit test over the stacked c-key
  extents and the visible b rows; `+0x2c`/`+0x34`/`+0x38` dispatch
  SystemWnd/save/load). `native::SaveTask` decodes the `sav_*` sprites
  before publishing any node, keeps the page/slot/selected/occupancy state,
  writes a save confirm as the live `0x44450` ground block through
  `HostServices::storage(client)` (`dragon.sav` namespace; the read-only
  mount is the read fallback) and applies a load confirm via `0x4228af`
  (`ground+0x33a0` restored, script frames cleared, `GameStart(0)` stores
  `+0x475fc`/`+0x47602` and allocates the next `Office`).
  `native::SystemWndTask` shows the `0x424013` entry and first frame. The
  ground block image maps the modelled fields at their native offsets; the
  adapter's save covers those fields only.
- 03.19: the `GameSave` window pages over the hundred slots — ten
  `sav_%c01..c10` tabs store their index in `ground+0x34` (`0x4227c6`), a row
  press selects `page*10 + row` (`0x422354`) and the occupancy table is the
  hundred `work+0x10..work+0x74` bytes; `save::SLOT_PAGES`/`SLOT_TOTAL` and
  the zero-based `dragon%02d.dat` numbering follow. `native::SystemWndTask`
  keeps its mode (`0x424013(1)`/`(0)`) and the three exit sprites
  (`sys_c00..c02`): `AoiVm::set_system_sound_option` maps the proven BGM/SE
  volume items onto `Command::SetAudioGain` (channels 0/1, `0..=0xf` clamp,
  linear `v*1000/0xf`), a confirmed `sys_c01` on an Office-opened window
  re-enters the `Title` chain (`Machine::return_to_title`, the
  `_AgsTaskFreeChildAll(0)` model) and a confirmed `sys_c02` halts the
  session (`_AgsexSystemEnd`). No quick-save/quick-load exists natively; the
  absence is recorded in `docs/native-api/aoi.md` from the enumerated
  dispatch sites, scripts and assets.
- 03.20: the message-window second batch — `ui::Ground` keeps the session
  history (`0x4010de`: 500 offsets at `ground+0x2fe4`, `0x30`-unit cuts via
  `0x401000`, the 0x44450 save block untouched), `native::LogWnd` pages it
  (`0x401217`; 20 visible rows, one-line and ±0x14 page steps, `0x1002`
  close), `MessageTask` publishes the `0x33` labels as their own rows with
  `hit_option`/`choice` resuming at `interp+0xf0[i]`, `confirmed` accepts
  the `0x401`/`0x2000`/`0x2` skip-and-close masks, and `native::Transition`
  ramps the `0xb` family-`0xa` fade into the title territory tint (rate 2,
  cap `0xf`, no sleep). No auto-advance exists; the absence is recorded in
  `docs/native-api/aoi.md` («No auto-advance mode exists») from the
  MessageWnd poll reads, the five panel handlers, the `ground+7` speed
  table and the script heaps.

Not implemented, and registered as such: Indeo 5 movie frames (ADR 0105),
`dragon.sav` field layout beyond the ten slot containers, `0x73`–`0x76`/`0x78`
semantics, the office HUD numbers and the expand/collapse slide
(`0x41fe50`/`0x41fa9f`, `_DTaskSpriteDirectionB/A`), the `work+0x4c` hotspot
(`0x41fd99`), the economy clamps of `0x41f74d`, the `GameSave`
confirm/cancel key ids (`0x14`/`0x15`/`0x16`), the `SystemWnd` `sys_b*`
source/on-off items and slider rectangles, `OmkMain`, territory composition
(`0x50`/`0x51`), the native `mes_b02` option row rectangles and `mes_b00`
sheet geometry, the `ground+7` speed-selector writer and the typewriter
reveal itself (`ground+0x47601` is set at open), and `0x405d08`'s `&`/`s`
markup handling.

## 编译

Compilation is `cargo test -p crysirror-aoi --release` on the local desktop
toolchain (macOS, arm64) and `cargo check --release -p crysirror-launch` for the
host registration. Both are pure build statements: they do not exercise the game
and grant no behavior evidence. PS Vita and Switch are **not compiled**: no
console host path exists for this adapter (see the README platform matrix).

## 行为

Every entry below names the command that produced it. Measurements are from
2026-12-05 on the copy named by `AOI_CENSUS_GAME`.

- 2026-12-05 — inventory denominators:
  `AOI_CENSUS_GAME=<copy> cargo run --release -p crysirror-aoi --example aoi_census`
  → `vfs_archives=19`, `vfs_entries=10599`, `box_scripts=352`,
  `instruction_units=81548`, `opcode_used=47`, `script_string_mismatch=0`,
  `unsegmented_scripts=0`.
- 2026-12-05 — read-only guarantee:
  `find <copy> | sort` before and after the census run compare equal, and no file
  is newer than the run stamp. No game byte enters the repository.
- 2026-12-05 — entry script runs to its end:
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test sparrow`
  → `aoi sparrow: outcome Halted, 55 executed (51 in the entry frame), 16 slots,
  0 draws, 8 recorded, 12 counters, 3 flags, 0 host commands`, and
  `0x38` opened `box.vfs/open.box/open00.txt`.
- 2026-12-05 — draw syscall on retail data: the same run prints
  `aoi sparrow: drawn ta06a00.iph 449x480 colours=65 args=[4, 5, 12]`, i.e. a
  real `.iph` from `st.vfs` decoded by the shared decoder into a scene command.
- 2026-12-05 — native title task:
  `cargo test -p crysirror-aoi --release --test adapter test_native_boot_reaches_title_task`
  → `aoi native: title drawn tit_a00.iph 640x1440` with one `PutVisual` recorded,
  and `aoi native: GameStart opened pro.box/pro00.txt, 29 title entries listed`.
- 2026-12-05 — runtime title hand-off (03.7):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter`
  → `aoi native: title tit_a00.iph 640x1440 after the entry script halted in 1
  steps`, i.e. `adapter::AoiVm` runs the retail `pro.box/pro00.txt` to its halt,
  draws the title frame through the shared decoder and yields `WaitForInput`
  instead of `Halted`; the synthetic half of the same file
  (`aoi_session_reaches_title_frame_after_script_halt`) shows one `PutVisual` and
  then no second draw, so the task runs once.
- 2026-12-06 — synthesized SE names resolve through the mount (03.10):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter
  -- --exact aoi_real_se_names_resolve_to_their_archive --nocapture`
  → `se_resolved=178 se_unbacked=822 se_ambiguous=0 example=__aoi/se/se000.wav`
  over the numbers `0x42` can spell (`se000`..`se999`). The copy carries 183
  `se*.wav` entries (178 in the three-digit spelling, five suffixed variants),
  all inside `se.vfs`, none carried by a second archive. `find <copy> | sort`
  before and after the run compare equal, and no file is newer than the run
  stamp. The synthetic half of the same file
  (`aoi_audio_paths_carry_the_host_mount_prefix`) covers the unbacked and
  two-archive cases this copy does not carry.
- 2026-12-06 — title menu chain (03.11), headless:
  `cargo test -p crysirror-aoi --release --test adapter -- --nocapture` →
  `aoi native: title menu after 50 frames (48 scroll), panel 4 of 12 slots,
  first entry Some("tit_a01.iph") bound to Some(GameStart)` and
  `aoi native: first entry dispatched GameStart, pro.box/pro00.txt drew
  __aoi/test/game.iph` on the synthetic fixture (no game data).
- 2026-12-06 — real-device delivery before/after (03.11): before this leaf the
  delivery acceptance stopped at the title with `enter: change=0.0000` (1/15):
  no menu state and no input consumption. This leaf implements the menu state
  and input consumption and exercises them in the headless replay above; **no
  game binary was executed for it**, so the delivery acceptance after the change
  is 未观察 until the desktop host runs it. The before value is kept here so it
  is not lost.
- 2026-12-07 — `0x38` absent container on retail data (03.12):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test sparrow`
  → `aoi sparrow: pro00 opened ["box.vfs/pro.box/pro03.txt"] at unit 33; the
  direct replay stops at opcode 0x70 ... no title panel is assembled`. On a
  fresh machine the first conditional open names `pro.box` entry 3; the
  direct script replay has no `Title` session, so `pro03`'s first menu command
  is refused by name. The 2026-12-05 entry "entry script runs to its end" is
  the record of the pre-03.12 reading (66 omitted-container calls never
  opened); it no longer describes the run.
- 2026-12-07 — GameStart three-frame hand-over, headless synthetic (03.12):
  `cargo test -p crysirror-aoi --release --test adapter -- --exact
  aoi_game_start_hands_over_to_office_and_first_scene --nocapture` →
  `aoi native: GameStart handed over to Office, N visuals, opened ["...pro.box/
  pro01.txt", "...ev0000.box/ev0000.txt"]` (fixture: title poll → `GameStart`
  → `pro00` registers slot 0 and opens its current container → `Office` paints
  the 640×480 `ofc_a00` territory, binds `ofc_b00..b09`, opens the numeric slot
  script; the yield is `WaitForInput`, not `Halted`).
- 2026-12-07 — Office territory on retail data (03.12): `ofc_a00.iph` decodes
  to 640×480 through the shared `aoi/iph` decoder (read from `chip.vfs`); the
  copy carries `ofc_b00..b08` but no `ofc_b09`, so the panel binds 9 of the 10
  native entries and names the omission. No game binary was executed; the
  desktop host's in-game frame is 未观察.
- 2026-12-07 — title after a real halting script (03.12):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter
  -- --exact aoi_native_title_after_real_entry_halt --nocapture` →
  `aoi native: title chain on tit_a00.iph 640x1440, 48 scroll frames, panel 4
  of 12 slots after the entry script halted in 1 steps`, with the boot script
  `end000.box/end000.txt` (two `0x06`). 03.12 fixes `pro.box/pro00.txt` as the
  `GameStart` script, not a boot script; the earlier replay that booted
  `pro00.txt` directly is superseded. The retail host config
  (`crysirror-launch`'s `detect/aoi.rs` still boots `pro.box/pro00.txt`) is an
  open integration point: with 03.13's message window the OP prompt would
  appear before the title. No device run was made.
- 2026-12-07 — message window, synthetic (03.13):
  `cargo test -p crysirror-aoi --release --test adapter -- --exact
  aoi_first_line_message_window_shows_prompt_and_advances --nocapture` →
  `aoi message: window restore=0x19 rows=3 choices=[26, 27]`: `0x30` + two
  `0x33` + `0x31` publish three rows through `Visual::Text` under
  `SIMPLE_TEXT_LAYOUT`, the `0x31` offset is the restore address, and a tap
  inside `0x1403` closes the window (rows removed) and resumes the script.
  The named negative anchor `aoi_message_window_without_text_fails_by_name`
  pins that `0x31` with an empty buffer names the opcode, `MessageWnd` and the
  empty buffer instead of opening a frame.
- 2026-12-07 — message heaps decode as GBK (03.13):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter
  -- --exact aoi_real_message_heaps_decode_as_gbk --nocapture` →
  `aoi message: pro00 non_ascii=3 prompt=true ev0002 voice=!EA0773 ->
  __aoi/voiceD/EA0773.aog`. All 31,273 non-ASCII strings of the 352 scripts
  decode with `encoding_rs::GBK` and zero replacement characters (Shift-JIS
  fails on 22,834); the `0x32` voice spelling `!stem` resolves to `<stem>.aog`
  on this copy. No retail string is copied into the repository.
- 2026-12-07 — retail first line reached (03.13):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter
  -- --exact aoi_real_game_start_reaches_the_op_prompt --nocapture` →
  `aoi message: retail GameStart reached the MessageWnd at restore 0x18d,
  3 rows, options [398, 416]` (= `0x18e`/`0x1a0`). The title chain from
  `end000.box/end000.txt` runs, the first entry dispatches `GameStart`, and
  `pro00`'s `0x30`/`0x33`/`0x31` opens the window; the copy is only read.
- 2026-12-07 — unobserved (03.13): the `MessageWnd` option hit geometry, its
  five sprite rectangles, the typewriter reveal and the `0x408816` targets are
  not decoded; the row layout is the adapter's documented model. Voice
  playback, the CJK host face (`SimHei`/黑体) and the Android font delivery
  were not run on a device; no game binary was executed for this leaf.

- 2026-12-07 — retail boot regression and its fix (delivery boot config):
  `AOI_CENSUS_GAME=<copy> cargo test -p crysirror-aoi --release --test adapter
  -- --exact aoi_retail_boot_config_starts_at_the_title --nocapture` boots
  `pro.box/pro00.txt` (the retail detection config) and fails at HEAD
  `4d46c158` with `opcode 0x70 at unit 68 (pc 0x02ba) is a title menu command,
  but no title panel is assembled ...` (reproduced in a clean worktree of that
  commit). Static cause: `Dragon.exe`'s startup chain `0x9d32` -> `0x409d47`
  -> `0x409d51` chains the `Title` task without any `0x402334` open, so
  `pro00.txt` is the `GameStart` payload (`0x422d72`), not a startup script;
  replaying it at startup let its `0x38` open `pro03` whose `0x70` rows
  (`0x4187c8` -> `_AgsTaskGroundWorkGet`, no panel read) ran before the title
  session existed. The adapter parks a boot configuration that names
  `native::BOOT_CONTAINER`/`BOOT_ENTRY` (`vm::Machine::park_game_start`) and
  starts the title on the first step; the `GameStart` dispatch runs the script.
  After the fix the same command prints `aoi native: retail boot config parked
  pro00, title after 50 frames, then pro00/pro03 wrote 3 ground rows and opened
  the window at 0x18d`. The 03.12 note that the retail host config "still boots
  `pro.box/pro00.txt` … the OP prompt would appear before the title" is
  corrected: the configuration names the `GameStart` script and is parked.
- 2026-12-07 — regression suite after the fix: `cargo test -p crysirror-aoi
  --release --test adapter` -> `21 passed` (the 19 pre-existing tests plus
  `aoi_game_start_script_waits_for_the_title_dispatch` and the gated
  `aoi_retail_boot_config_starts_at_the_title`); with
  `AOI_CENSUS_GAME=<copy>` the same suite is `21 passed`, including
  `aoi_native_title_after_real_entry_halt` (`title chain on tit_a00.iph
  640x1440, 48 scroll frames, panel 4 of 12 slots after the entry script
  halted in 1 steps`). No game binary was executed and no device run was made.

- 2026-12-07 — Office save entry and slot window (03.15b), headless synthetic:
  `cargo test -p crysirror-aoi --release --test adapter -- --exact
  aoi_office_save_button_opens_the_slot_window --nocapture` → the fixture's
  title poll dispatches `GameStart`, the Office init creates `ofc_c00/c02/c03`,
  a pointer press on `ofc_c02` (save key) plus a `0x1403` trigger opens
  `GameSave(1)`, which decodes `sav_a00/a01`, `sav_c00`, `sav_c01..c10`,
  `sav_c11`, `sav_c12` through the shared decoder and yields `WaitForInput`.
- 2026-12-07 — save/load round trip through the client save namespace
  (03.15b): the same fixture's save window writes `dragon.sav/dragon00.dat`
  on the select-then-confirm input model; the test reads it back through
  `HostServices::storage`, `save::SlotContainer::decode` yields the live
  ground block, `mut.box` then adds a second row, and the load window
  (`ofc_c03`) stages the file's block and `0x4228af` restores it
  (`GameStart(0)` stores `+0x475fc`; the fresh `Office` second frame tail
  clears `+0x47602`). Command: `cargo test -p crysirror-aoi --release --test
  adapter -- --exact aoi_save_slot_roundtrip_restores_the_ground_block
  --nocapture`.
- 2026-12-07 — missing slot assets, named negative anchor (03.15b):
  `aoi_save_window_without_slot_assets_fails_by_name` omits `sav_c00` (first)
  and `sav_c01` (second) from the fixture and pins that the save key fails
  with the entry name and `0x421b10` in the message, publishes no `sav_*`
  node and leaves no empty window. Unobserved: no device run was made for
  03.15b, and a slot file written by the original program is not decoded
  (only the adapter's own image is read back), so loading one is 未观察.
- 2026-12-07 — GameSave hundred-slot paging (03.19), headless synthetic:
  `cargo test -p crysirror-aoi --release --test adapter -- --exact
  aoi_save_pages_switch_across_ten_page_tabs` → the fixture seeds slots
  0/15/99, the window binds ten page tabs and ten row frames, the hundred
  occupancy bytes read `[0]=[15]=[99]=true` with their neighbours empty, a
  tab hit moves `ground.save_page()`/`work+4` to 1 then 9, a page-9 row-0
  press selects slot 90 and the confirm writes `dragon.sav/dragon90.dat`
  whose decoded block equals the live ground block. The named negative
  anchor `aoi_save_page_out_of_range_fails_by_name` pins that a
  `ground+0x34` of 10 refuses to open (no half-drawn window) and that
  `save::slot_entry(100)` names the ten-page, 100-slot table.
- 2026-12-07 — SystemWnd sound items and exits (03.19), headless synthetic:
  `aoi_system_window_applies_proven_sound_options` applies code 0 = 9 and
  code 1 = 3 and receives gains 600/200 milli on channels 0/1, then clamps
  code 0 = 0x63 to gain 1000 (`0x42498a` `0..=0xf`); the negative anchor
  `aoi_system_window_unknown_option_fails_by_name` pins that code 2 fails by
  name with no gain command and the session keeps the message.
  `aoi_system_window_office_exit_returns_to_title` presses the `sys_c01`
  band on an Office-opened window and the session drops the Office, keeps
  the ground block (page 0) and runs the fresh Title chain
  (`Machine::return_to_title`, the `_AgsTaskFreeChildAll(0)` model);
  `aoi_system_window_end_game_halts_the_session` presses `sys_c02` and the
  session yields `Halted` and stays halted.
- 2026-12-07 — batch regression, headless: `cargo test -p crysirror-aoi
  --release` → `37` adapter tests and the archive/census/media/readme/
  sparrow/vm suites all `ok`, 0 failed; with `AOI_CENSUS_GAME=<copy>` the
  adapter suite prints `test result: ok. 37 passed` with the five real-data
  anchors (`aoi_retail_boot_config_starts_at_the_title`,
  `aoi_native_title_after_real_entry_halt`,
  `aoi_real_game_start_reaches_the_op_prompt`,
  `aoi_real_message_heaps_decode_as_gbk`,
  `aoi_real_se_names_resolve_to_their_archive`) green. The copy is read
  only; no game binary was executed for this batch and no device run was
  made.
- 2026-12-07 — quick-save/quick-load absence (03.19), static: the delivery
  step has no native UI — the enumeration (the two `0x421b10` dispatch
  sites, the sound-only `0x424013` poll, the save-free script heaps and
  opcode table, the complete 28-row `sav_*` asset family) is recorded in
  `docs/native-api/aoi.md` («No quick-save or quick-load entry exists»).
  This is a source-level absence, not an observed behavior: a device run
  cannot exercise a window that does not exist, so the delivery step maps
  onto the GameSave 存/读 path or stays a named skip.
- 2026-12-07 — message window second batch (03.20), headless synthetic:
  `aoi_backlog_window_pages_the_session_history` (the `mes_a05` click opens
  `LogWnd`, 20 shared-text rows, snapshot roundtrip, `0x1002` close),
  `aoi_backlog_button_needs_a_left_press`, `aoi_backlog_page_keys_scroll_by_the_native_step`
  (`PAGE_DOWN` +0x14, `PAGE_UP` -0x14, arrows ±1) and
  `aoi_backlog_scroll_clamps_at_the_history_edges` (top holds at
  `0..=total-20`); `aoi_message_choice_rows_resume_at_the_tapped_option`
  (row tap resumes at the option target; the two targets issue `0x41`/
  `0x42` commands) and `aoi_message_choice_table_over_the_limit_fails_by_name`
  (11th `0x33` names `0x403ff1`); `aoi_held_skip_keys_close_the_message_window`
  (Ctrl/right hold, default index 0) and `aoi_held_shift_does_not_close_the_message`;
  `aoi_title_transition_ramps_the_territory_fade` (tint alphas 0, 34, …,
  238, then 255 from frame 9; monotone over the 48 scroll frames) and
  `aoi_transition_rejects_unmeasured_effects` (family 0x14 / digit 2 /
  negative named). All green in `cargo test -p crysirror-aoi --release
  --test adapter` (47 tests); the retail copy was read only and no game
  binary was executed.
- 2026-12-07 — auto-advance absence (03.20), static: the delivery step has
  no native entry — the MessageWnd poll reads keys/wheel only (no frame
  clock), its five panel handlers are enumerated, `ground+7` is the
  typewriter speed selector and the script heaps hold no auto label. The
  enumeration is recorded in `docs/native-api/aoi.md` («No auto-advance
  mode exists»); the delivery step maps onto repeated confirmations or
  stays a named skip (⊘ 伪造自动模式).
- 2026-12-05 — unobserved: the `.agf` image path (this copy carries no `.agf`
  file) is source implemented in the shared decoder and guarded by a synthetic
  fixture; it is **not** behavior observed. `0x07`'s wait unit, `0x52`'s three
  operands, the `AoiOgg` header fields after the magic, the `dragon.sav` layout
  and every captured or refused `Open` syscall are **not** observed either.
- 2026-12-05 — not observed: no window, GPU or audio device ever ran this
  adapter; all behavior evidence comes from the headless `RecordingHost`.
- 2026-12-10 — host input mapping (delivery control plane), headless
  synthetic: `cargo test -p crysirror-aoi --release` → the new
  `aoi_left_right_reach_the_ags_direction_bits`,
  `aoi_escape_reaches_the_ags_cancel_bit`,
  `aoi_ctrl_carries_the_cancel_and_skip_bits` and
  `aoi_template_keys_follow_the_measured_ags_table` pin the host→AGS rows of
  `docs/native-api/aoi.md` §Input bit table (`vm::ags_button_bits`): LEFT/
  RIGHT move from host bits 2/3 onto the table's bits 6/7 (UP/DOWN stay on
  4/5), ESC (host bit19) sets the Esc bit12 instead of the F4 bit19, the
  template's CTRL carries bits 12+13, and TAB/letters/page keys set nothing.
  The adapter suites now press host keys (`ENTER`, `MOUSE_LEFT`,
  `MOUSE_RIGHT`, `ESCAPE`, `CTRL`, `SHIFT`, `UP`/`DOWN`) through the
  translation. No device run was made for this change; whether the title
  itself consumes an arrow bit is engine behavior — its polls are
  pointer-driven and the only decoded arrow readers are `LogWnd`'s one-line
  keys — so the delivery control plane's arrow steps are 未观察 on device.
- 2026-12-11 — script key census + port-declared title keys, read-only over the
  retail copy plus headless synthetic: a full walk of every `*.vfs` → `AOIBOX8`
  → `AOIEV8` body (352 scripts, 81,548 instruction units, 47 opcodes, 41,386
  heap strings) decoded with `vm::layout` reports **0** heap entries naming a
  key API, **1** opcode whose handler reads the AGS key block (`0x07` →
  `0x403338` → `_CTaskWait@16(v,0x1403,0x2000,2)`) and **244** wait sites in 90
  scripts, so ENTER (bit 10) and ESC (bit 12) have script consumers and the
  direction (4..7) and page rows have none. Every numeric operand equal to a
  candidate VK value is a script slot index, a comparison value or a branch
  target (e.g. `ho1001[0x16a5]` compares `counter 0x4000` to 27;
  `pro01[0xaf]` stores into counter slot `0x1b`; `pro01[0x224]` stores the
  `0x28` random branch's value 37). The census table and the per-key owner split
  are in `docs/native-api/aoi.md` §Script key-code census. Reproduce with
  `AOI_CENSUS_GAME=<retail root> cargo test -p crysirror-aoi --release`:
  `aoi_escape_closes_the_save_window` (ESC closes the open `GameSave(0)` window
  through the engine's `_AgsKeyTrg & 0x1002`) and the pointer-priority negative
  `aoi_title_hovered_escape_keeps_the_engine_dispatch` are headless synthetic;
  `aoi_log_window_arrows_scroll_on_the_retail_scripts` and
  `aoi_page_keys_turn_the_open_log_window` run over the retail copy and press
  the keys while `0x401217` owns the frame. The title's D-pad and back key are
  **port-declared, not engine rows** (`native::PORT_TITLE_*`;
  `aoi_title_arrows_move_the_menu_selection`,
  `aoi_title_enter_runs_the_selected_entry`,
  `aoi_title_escape_dispatches_the_exit_entry`, with the negatives
  `aoi_title_selection_needs_a_confirm` and
  `aoi_title_arrows_before_the_poll_segment_do_not_select`). No device run was
  made for this change: the phone frame's key mask and the window-level
  behaviour stay 未观察 on hardware.
