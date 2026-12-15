# KiriKiri and WillPlus packaging — 2026-12-06

Implementation:
- `crates/crysirror-engine/src/services.rs`: `("layer","set_blend")` op,
  `Layers.setBlend` method and `LayerCommand::SetBlend` mapping.
- `crates/crysirror-krkr/src/host.rs`: ltOpaque presentation roots get the
  stored-byte `opaque_scalar256` blend (`force_output_opaque`) after their
  first present, so stored RGB displays without source alpha.
- `crates/crysirror-krkr/src/piled_copy.rs`: ltOpaque sources are admitted
  (the presentation blend represents them); the refusal diagnostic names the
  failing layer slot and profile. The old straight-alpha deviation log is gone.
- `crates/crysirror-scene/src/layer/crossfade.rs`: isolated crossfade sides
  accept `StoredByte` subtree blends (each side renders into its own surface
  via `render_subtree_input`).
- `crates/crysirror-krkr/src/video.rs`: `VideoOverlay.prepare` without an open
  video posts the `perPrepare` period instead of raising; the KAG Movie
  wrapper already reports the failed open.

Compilation: `cargo build --release` workspace checks pass with toolchain
1.95.0. Both APKs were rebuilt with the pc2android pipeline from the workspace
source tree at `/Users/pengweiye/Documents/codes/crysirror`.

Tests (`cargo test --release -p crysirror-krkr -p crysirror-scene`):
- krkr: all green (`engine_bridge`, `line_plugin`, `piled_copy`,
  `startup_arguments`, `video_overlay`, ...).
- scene: green except `source_crop::
  crop_remaps_atlas_uvs_before_rotation_and_preserves_children_and_content_size`
  (pre-existing, see below).
- Reconciled stale expectations from the PR #26 merge: `piled_copy` raw-image
  test pumps ticks until the async `loadImages` resource wait completes;
  `startup_arguments` pins the template-less `WIN32Dialog.open` answer-0
  contract (with the one-shot log); `menu_collision` now pins that a menu owns
  the click and never admits it to native routes; `canvas_draw_subtree` pins
  the opaque base node plus the two appended draws; `canvas_subtree_snapshot`
  pins captured additive blends and the bounded-clip requirement for partial
  group alpha plus root-crossing crossfade rejection; `layer_matrix` pins the
  world-depth hierarchy acceptance (edge-on plane projects no primitives);
  `layer_visual_motion` keeps zero-crossing scale endpoints legal and rejects
  out-of-bounds endpoints; `vertical_slider` focuses through activation (the
  `Focus` command is text-field-only).

Behaviour (desktop host, headless, `--no-audio`):
- 膣内の異物: title sequence (R-18 notice, brand logo, title menu) runs with
  error `None`; before the change it stopped at `Layer.piledCopy source
  type=1 ... requires normal-alpha or proven opaque source content`, then at
  `isolated crossfade requires normal subtree blends`.

Device (Android 16 emulator, 2400x1080 landscape):
- 膣内の異物 (package `com.p2a.chinai`), APK sha256
  `de3b754f48408fd2fea1036653826ca00d1393998a3c5628829ca01642649a91`:
  boot notices, brand logo and the title menu render; はじめから reaches the
  classroom scene with Chinese dialogue (「那个……元哉同学。你要不要帮我一下呀？」).
  The title/menu captions remain Japanese because they come from UI images, not
  from the rewritten KAG scripts.
- 九人 (package `com.p2a.jiuren`), APK sha256
  `909bd9c6fd3557c489c3b104e73ac3595041c042df6c5e9037ff240e37f9b65d`:
  title renders; はじめから reaches the classroom scene with Chinese dialogue
  (「变化得没有让我讨厌的地步啊」) through the SJIS tunnel table. The pipeline
  reported `wrote 188 localized WS2 scripts across 13 Pulltop ARC files (990
  SJIS tunnel characters)`.

Coverage gap (2026-12-06): the device checks above cover only title, start and
the first dialogue. Save/load, quick save/load, backlog, auto/skip, settings,
return-to-title, choices, transition rules and missing-asset paths were not
exercised for either package. For 九人, WillPlus still lists decode-only
opcodes without an executor route (docs/native-api/willplus.md) and 13
`is not connected` failure sites; whether the game reaches one, and whether its
save round-trip holds, is unverified. The KAG scroll and `Scripts.eval` defects
do not apply to the AdvHD VM (screen transitions 0x64-0x66 are handled and
there is no TJS eval path).

Packaging notes:
- The pc2android CrySirror pipeline builds from `CRYSIRROR_SOURCE`; the
  workspace tree is the authoritative source because it carries the streaming
  host contract (`asset_apk`/`asset_entry`/`cache_dir` plus
  `crysirror-launch/src/apk_storage.rs`). The auto-managed
  `~/.pc2android/crysirror` checkout (fork HEAD 555be625) lacks it and fails
  at session start with `unknown field asset_apk`; pc2android only refreshes
  that managed copy, never an explicit `CRYSIRROR_SOURCE`.
- `plan_localization` routes `auto` to `none` unless a workbook or standard
  table exists inside the `--source` tree; the 九人 table was placed at
  `Data/九人.table.tsv` (36 373 filled rows) and the dry run then reported
  `将使用标准表 ...（36373 条）`. 膣内の異物 used `--localization-source hymt3`
  (Hy-MT3-1.8B, 9 952 entries at ~5.5 rows/s, 244 language-gate reminders,
  32 KAG scripts rewritten into the XP3; table exported to the out dir).

Discovered pre-existing defect (not from this work):
- `source_crop::crop_remaps_atlas_uvs_before_rotation_and_preserves_children_and_content_size`
  fails at HEAD: with the parent rotated by 90° and carrying `source_crop`,
  the parent primitive renders (cropped) but the child primitive is dropped;
  without the rotation both render. Minimal repro: the test as written in
  `crates/crysirror-scene/tests/source_crop.rs`. The file was left at HEAD
  state; fixing the hierarchy culling needs a dedicated change.

## Interim rebuild with the transition fallback — 2026-12-06

APK sha256 `4cb3eb521ad3b004bdd460304f2b853e510e19cbd2b178d1a027b2e6184d55c1`
(944 439 158 bytes), built from the workspace tree with:

- `Layer.beginTransition("scroll", ...)` no longer aborts. The pair runs as a
  crossfade with the same duration, exchange and `[wt]` completion semantics
  and logs `KAG scroll transition runs as a crossfade...` once. Product-lineup
  paging and the event-CG scroll macro keep the scenario moving instead of
  raising a Conductor error dialog.
- `Scripts.eval` failures log the failing expression
  (`Scripts.eval failed: ...; source="..."`, truncated and escaped), so the
  runtime-built `KwlF` expression can be captured from the device log.

Open defects:

- The real KAG scroll transition (four `from` directions, three `stay` modes)
  still needs the shared slide effect. The crossfade is interim and does not
  close the defect.
- The `KwlF` eval failure is undiagnosed. Reproduce with this build and read
  the logged source, then fix it at its origin (script, localization rewrite
  or save/bookmark decode path).
- Interaction-path verification for this build (page turning both ways,
  event-CG scroll, save/load round-trip) is not run yet.

## AdvHD system menu clicks and save overlay — 2026-12-07

Builds (pc2android pipeline from the workspace tree):

- v4 `4114620975c528d83b0b051abd299744185cd597501bd94eee6283d060a290c9`
  added `AdvHD click ...` log lines in `crysirror_willplus::message`.
- v5 `89e6a68edac7850079d982065bb426261f725c8e90042631b078cbc33ec005e3`
  added per-set hit scans for left clicks.

Observed with v4/v5 on the emulator (logcat `AdvHD click`):

- Working targets: the gear button `Msg01` record 18 (opens the system
  menu), `configBase01` record 10 (デキスト page switch),
  `configBase01` record 53 (ゲームに戻る), `configBase01` record 63
  (タイトルに戻る), `Dialog01` record 4 (はい). The confirm dialog renders
  its scroll art, text and both buttons normally.
- The menu セーブ/ロード buttons produce no hit: a click at their drawn
  position scans `configBase` (42 items), `overlay` and `system` and every
  set answers `none`, so no `onLButtonDown` action runs. The toolbar
  セーブ hits `Msg01` record 13 but no save page opens either.
- Clicking the gallery NMS tab raises
  `AdvHD Lua onLButtonUp: ?:18161: AdvHD io.open("savenmsBookMark.dat", "w")
  would write the game directory`: the scripts keep CWD bookkeeping files
  beside the game and the adapter refused writes outside `save/`.

Change (uncommitted): `io.open`/`os.remove` now treat CWD-relative script
paths as a save overlay — writes/removes go to the client's Save mount under
the same relative name and reads consult the overlay before the asset tree
(`lua_overlay_path` in `crates/crysirror-willplus/src/vm.rs`). Unit tests
pass (`cargo test -p crysirror-willplus --release --lib`, 9 green).

Pending: a v6 build (same pipeline, sha recorded after the build) checks
whether the overlay unblocks the save/load pages, and whether the menu
セーブ/ロード records need their own `setSubLayerHitTest` diagnosis (the
all-set scan currently answers `none` there).

### v7 diagnostic build (openConfig tracing)

A v7 build adds three probes: `message.rs` logs `AdvHD openConfig args=...
transition=...` from `Machine::lua_call`, a per-set hit scan on left taps
(`AdvHD click set <name> items=<n> -> ...`) and a `AdvHD hitmap <set>:` line
listing each Pna item's hittable records. The first v7 packaging run was
killed by the OS (gradle SIGKILL under memory pressure); the retry writes
`/tmp/p2a-jiuren-v7b/九人-CrySirror.apk`.

On-device check (v7b): install, start, `はじめから` (tap 600,546), gear
(1342,854), menu セーブ (348,876), then
`adb logcat -d | grep -E "openConfig|hitmap|AdvHD click target"`.

- `AdvHD openConfig args=[Integer(4), Bool(false)] transition=<bool>` present:
  the command reached `openConfig`; a no-op page open is an early return
  inside the Lua function (`LUA_STATE_TRANSITION == true`, or an existing
  `g_Menu.Config.ptr` with enabled/effect set).
- Line absent: the click command never dispatches — the configBase
  `MenuLButtonUp` path is missing; the global `onLButtonUp` only handles the
  `system` set (gesture table), while `onLButtonDown` also routes
  `configBase` through `g_Menu.*.MenuLButtonDown`.

Static findings from the decompiled `LegacyGame.lua` (unluac 1.3.0,
`--annotate-source`): toolbar commands 9/10 call `openConfig(4/5)`; the
`system` gesture table `g_gestureFunc` seeds only four entries
(`6, 0, 5, 2` → QuickLoad, Skip, QuickSave, Auto); `MenuButton.mouseLup`
returns the button command only when down and up resolve to the same
record and `MenuButtonJobPos` executes commands for `"LU"` only. The gallery
NMS tab additionally fails in `SetDropBetween`: `NmsMenu.NmsDrop.DropBetween0`
is nil (MenuButtonSet stored nil), so every tick raises
`attempt to index a nil value (field 'bt_SetActive')` and the app ANRs.

Also fixed since v6: `crysirror_lua` unit tests for the CWD overlay path
(`cargo test -p crysirror-willplus --release --lib`, 9 green) and the
`openConfig`/hitmap probes compile clean.

## v7c run and the menu release fix — 2026-12-07

v7c APK sha256 `b1b2616d3deb9511ef4e54ab9e4feb6c48a0b66aa3b415cd11b2681fb0f0fdc9`
(3 114 181 502 bytes). The first two v7 packaging runs died (gradle SIGKILL
under memory pressure, then ENOSPC); re-running after removing the expired
`/tmp/p2a-jiuren-v{2..5,7}` build trees finished cleanly.

On-device evidence (logcat, `crysirror_willplus::message` probes):

- `AdvHD hitmap titleMenu: titleBase01=[35, 40, 45, 50, 55]`
- `AdvHD hitmap system: Msg01=[3, 8, 13, 18, 28, 38, 43, 48, 53]` (the gear
  is record 18 and opens the menu; the other three Msg01 items carry no hit
  records)
- `AdvHD hitmap configBase: configBase01=[4, 10, 16, 22, 28, 34, 53, 58, 63,
  68]` — record 34 (セーブ) is hittable, no record for ロード is, and
- tapping record 34 logs `hit=Some(("configBase01", 34))` but **no
  `AdvHD openConfig` line**, so the release command never reaches the Lua
  command table.

Fix (in tree): the scripts' global `onLButtonUp` only dispatches the
`system` gesture table; menu layers only reach `MenuLButtonUp` (where
`mouseLup` resolves the button command) through `onLButtonDown`'s `g_Menu`
scan. The adapter now compiles a small helper at boot
(`__crysirrorMenuButtonUp` in `crates/crysirror-willplus/src/vm.rs`) that
finds the open menu whose `MenuInf.SetName` matches the event set and calls
its `MenuLButtonUp`, and `message.rs` delivers non-`system`/non-`dialog`
releases through it (mouseLup clears the down state, so double delivery is
inert). Unit tests stay green; the v8 APK check (menu セーブ opens the save
page) is pending.

v8 APK sha256 `37010f1cbabcf617cdc7e391a1252fdd3e94fbc9fe400d5b75cd782885814cd8`.
On device the menu セーブ tap still logs `hit=Some(("configBase01", 34))` with no
`AdvHD openConfig` line and no page switch, so delivering the release to
`MenuLButtonUp` alone does not reach the command: `mouseLup` resolves commands
through `MenuButton.dataList`, whose lists (`MenuButtonData`, ...) appear to
carry no configBase buttons, and `MenuButtonData` is only ever set as an empty
table in `MenuInit`. Next diagnosis: log the `MenuButton.dataList` keys/sizes
and the `mouseLdown`/`mouseLup` return values to find where the button objects
(which do exist — the hit records are set) are registered in the original
routing.

## Menu click chain — final mechanism (v9-v17) — 2026-12-07

The menu セーブ/ロード tap investigation converged. Full chain proven on
device (v9-v17 logs): LuaUI hit → `onLButtonDown` → `g_Menu` scan →
`MenuLButtonDown` → `mouseLdown`(changeButton over the Button dataList) →
release → `MenuLButtonUp` → `mouseLup`(selCursor==selDownCursor) → `bt_l`
command → `MenuButtonJobPos("LU")` → the Config override dispatches to
`MenuPage/DataPage/P7/P8_ButtonJobLU` → save/load page.

Findings per layer:
- **Hit data and dataList are correct.** v10: `MenuButtonData` holds all 14
  configBase buttons (System:4 … Save:34 … quit:68) with matching hit
  numbers; taps land on the right records.
- **The hit replacement after a click is game design, not an adapter bug.**
  v17 dumped `configBase01` sub records: after the first Save tap the hit
  records change from `[4,10,16,22,28,34,…]` to `[4,10,16,22,28,40,…]` —
  the scripts swap Save(34) for Load(40) while a click is processed; the
  restore runs inside `mouseLup`'s success path. (The earlier initSubLayer
  hit fix in v16 was therefore irrelevant; keep or revert independently.)
- **The single remaining blocker is the `pageEffect` gate.** At every tap's
  release `MenuInf.pageEffect` is still true, so `GetMenuMouseEnable()` is
  false and `mouseLup` never runs — neither the command nor the hit
  restore happens. `pageEffect` is cleared by `Config.MenuEffect` only when
  `lua_Layers.isEffect("configBase","ConfigPage")` is false (v15 logs show
  the initial transition does end after ~50 ms). The hover preview
  transition (`effectCfg1Preview`: setEffect OPACITY delta 1, duration
  100 ms, startEffect loops 0 — duration fixed at 100, `getEffectRate`
  returns the LUA_SKIPSPEED selector) is restarted by the button's hover
  animation path (`bt_PlayAnim`) while the pointer stays on the button, so
  `isEffect` stays true through a 300 ms press. The original engine's
  behaviour under the same restart pattern needs one more comparison
  before changing this: either the restart should not happen on the click
  path (move-only hover) or `GetMenuMouseEnable` must tolerate the
  preview transition.

Diagnostic builds v9-v17 (each 3.1 GB, kept in /tmp; v14/v15/v17 rebuilt
once after ENOSPC with stale build trees removed): hash for v16/v17 and
the log files live beside this note's workflow. Tests stayed green
(willplus 9) throughout.

## v18-v22 — direct menu delivery and the argument-order defect — 2026-12-07

v18 added preview-transition diagnostics (80 `startEffect ConfigPage` on the
first tap, restarted on move). v19 shortened the helper log after logcat
truncated it. v20 bypassed the release gate only; v21 bypassed both sides
(`__crysirrorMenuButtonDown`/`Up` calling `mouseLdown`/`mouseLup` directly).
Both still produced no command. The v21 log decodes to the remaining two
defects:

- **Argument shift.** `onLButtonDown(set, a1..a5)` forwards
  `p:MenuLButtonDown(set, a1..a5)`; that function calls
  `mouseLdown(a2, a3, a4, a5, a6)`, i.e. the set name is consumed and
  `mouseLdown` receives the event's `(key, record, x, y, flag)` —
  `bt_change` compares `SubLayer.hit.no == record` (its second argument).
  The v20/v21 helpers passed `set` as the first argument, shifting
  everything: `bt_change` compared the hit number against the string
  `"configBase01"` and no button matched. v21 release probe: press left
  `sel=-1/-1`; release resolved `selCursor=System` through the record-less
  fallback but `selDownCursor` was -1, so no command.
- **Missing job dispatch.** Even a successful `mouseLup` only returns the
  selected button's `bt_l`; the command runs in
  `MenuButtonJobPos(ret, "LU", x, y)`, which `MenuLButtonDown/Up` invoke
  unconditionally after the mouse call (Config override dispatches ret
  1..13 to `initConfigPage`, 101..500 to the DataPage jobs). The v20/v21
  helpers discarded the return value.

v22 rewrites the helper chunk (`MENU_BUTTON_HELPERS`, vm.rs): full job
replication with the original argument order, returning `(true, ret)` for
the host log. Only `pageEffect` is ignored — `enabled`/`effect` still gate,
matching the native check as far as the scripts express it. A second
delivery is inert because `mouseLup` clears `selDownCursor`.

Status: compiled (willplus check/test green, 9 tests); device validation of
the セーブ page opening is pending.

## v22 device result and the Lua-dialect file-name defect (v23-v24) — 2026-12-07

v22 (argument-order + MenuButtonJobPos replication) verified on the emulator
`emulator-5554` (APK sha256 b1882308492e225694629783bdf1080ef9cceaba9c9ae06e6c98d9f3e01e1d4b):
tap gear then セーブ — press helper returned `[true, 4.0]`, the game's own
`MenuLButtonUp` gate passed at release and ran `mouseLup` + `MenuButtonJobPos
("LU", 4)`; the log shows the `initConfigPage(4)` transition (80
`startEffect ConfigPage` incl. SaveThumbnail001..010) and the screenshot shows
the save page. The extra helper release was inert (`[true, 0.0]`).

The page frame grid stayed empty. v23 diagnostics (same flow) show why:

    W AdvHD insertLayer configBase/ConfigPage005 failed (sys_config_P4.0.pna):
      AdvHD resource "sys_config_P4.0.pna" is absent from the mounted archives
    W AdvHD insertLayer configBase/ConfigPage004 failed (sys_config_P4.0.pna):
      ... same ...

`ConfigGetPageFileName` builds the name as `"sys_config_P" .. page .. ".pna"`;
the scripts are Lua 5.1, whose number formatting (`%.14g`) prints `4`, but the
VM ran with the default Lua 5.3 dialect, where `tostring(4.0)` yields `"4.0"`.
The page layer was never inserted, so the grid (and the hit tests registered
on it) never existed. `Machine::new` now builds the VM with
`Dialect::Lua51` (crysirror-lua already provides 5.1 number formatting,
`__len`/`__eq` and error semantics); willplus tests stay green (9).

Status: v24 built with the dialect fix and the insert/remove diagnostics;
device validation of the grid and slot taps is pending.

## v24 device result — save/load page functional — 2026-12-07

v24 (Lua 5.1 dialect) on emulator-5554, same tap path (title → gear →
セーブ):

- `insertLayer configBase/ConfigPage004 ok (sys_config_P4.pna)`; the save
  page renders the 10 slot grid, page buttons and A/Q.
- Tap slot 001: hit `("ConfigPage004", 633)`, press helper returned
  `[true, 431.0]`; the release frame ran the game's `mouseLup` +
  `MenuButtonJobPos("LU", 431)` and `DataPage_ButtonJobLU` queued
  `LUA_PROCESS_SAVEGAME(1)`. `run_processes` wrote
  `willplus_001.sav` (3902 bytes) and `willplus_system.json` under
  `/sdcard/Android/data/com.p2a.jiuren/files/saves/bundled/willplus/local-installed/save/`.
- The slot stays blank until the page is re-entered (the scripts only call
  `SetConfigButtonActive` after the save; no in-place thumbnail refresh), then
  shows the thumbnail with `New` and `2026/12/07 05:13`.
- Load page: slot 001 shows the saved thumbnail; tapping it opens the
  rendered 確認 dialog (`データをロードします よろしいですか？` はい/いいえ);
  はい returns to the saved scene (sky/street with the message window).

Both the `saves` mount path and the save/load command chain are verified for
this title. The in-place refresh gap matches the script (no `initThumbnail`
after `SAVEGAME`); page re-entry initialises it.

## v25 delivery build — save/load re-verified — 2026-12-07

The v24 build tree was removed together with the temporary directories, so
the delivered package was rebuilt from the same worktree (v24 WillPlus fixes
included) as `九人-CrySirror.apk`, sha256
`81dcc9210e6e47efc8c9b691408111d2e1af7dbb7a08d1a563b01c54292dc84a`
(3 114 197 938 bytes; localization remediation unchanged: 188 WS2 scripts
across 13 PullARC files).

On-device re-check (emulator-5554, retained v24 saves):

- つづきから opens the load page (`insertLayer configBase/ConfigPage005 ok`);
  slot 001 shows the saved thumbnail (New, 2026/12/07 05:13).
- Slot tap → 「データをロードします よろしいですか？」はい restores the saved
  sky/street scene with 「雅人：『……』」; advancing shows the next line
  「6年……了吧。」 — the save/load chain holds on this build
  (`/tmp/jrn-v25-01..05*.png`).
