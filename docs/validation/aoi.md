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
  operand layout, each carrying its native handler address; 24 dispatch with an
  established effect, 22 are `Open` in the captured form (advance, request in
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
- `vm::Machine` input block: the host `InputFrame` is pumped per tick into
  `_AgsKeyTrg`/`_AgsKeyCnt`/`_AgsKeyMouseX/Y`, the `+0x14` gate lock swallows
  the whole block (keys 0, pointer -1), and `0x07` is the `_CTaskWait@16`
  per-tick predicate (`v` frames, masks `0x1403`/`0x2000`/`2`).
- `ui::{UiPanel, Ground}`: the title menu's twelve `_MTaskAgsexButtonEntrySp`
  slots and the 500-row record table; `0x70`/`0x71`/`0x77` act on the table and
  fail by name before the title panel is assembled.

Not implemented, and registered as such: Indeo 5 movie frames (ADR 0105),
`dragon.sav` field layout, `0x73`–`0x76`/`0x78` semantics, the in-game button
tasks beyond the title panel, the `GameSave`/`SystemWnd`/`OmkMain` sub-tasks,
territory composition (`0x50`/`0x51`).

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
- 2026-12-05 — unobserved: the `.agf` image path (this copy carries no `.agf`
  file) is source implemented in the shared decoder and guarded by a synthetic
  fixture; it is **not** behavior observed. `0x07`'s wait unit, `0x52`'s three
  operands, the `AoiOgg` header fields after the magic, the `dragon.sav` layout
  and every captured or refused `Open` syscall are **not** observed either.
- 2026-12-05 — not observed: no window, GPU or audio device ever ran this
  adapter; all behavior evidence comes from the headless `RecordingHost`.
