# SRPG Studio self-admitted technical debt

All entries are adjudicated for M2 in `crates/crysirror-srpgstudio/open-ledger.tsv`
(2026-12-15): each heading carries its terminal category (`implemented`,
`unsupported`, `unreachable`, `host-substitute` or `preprocess-substitute`;
vocabulary in `docs/native-api/open-adjudication.md`). Adjudicating an entry does
not delete a refusal path: the named `bail!` sites stay in code.

## SATD-srpgstudio-host-denominator

**M2 adjudication (2026-12-15): `unreachable`.** The residual is the 33 declared
`IRootItem` members with zero call sites in the 255 retail script units
(`DENOMINATOR = 131` vs `ROOT_MEMBERS = 98`); each is a ledger row
`srpg-root-unexercised-*` with static callsite evidence.

**Scope and current location.** `DENOMINATOR`, `SATD_DENOMINATOR` and the
[`ROOT_MEMBERS`](src/host_api.rs) table. The affected behaviour is the declared
size of the `root.*` host surface.

**Remaining work.** The declared total is established: the embedded `MyScriptLib`
type library parses as an MSFT library with 169 type infos, and interface
`IRootItem` (IID `{936AF951-DAA3-40E5-B20A-16E6B0233778}`, DISPATCH kind)
declares 131 functions, each with its DISPID, its vtable slot and its parameter
list. `DENOMINATOR` now carries that number, and `ROOT_MEMBERS` holds the 98
members this copy's 255 units reach. The 33 declared members the copy never
calls have no call site to read and are deliberately **not** rows:
`setAppScreenMode`, `setAppSoftScreenSize`, `getFullScreenModeFromGameIni`,
`setSoftwareFullScreenInterpolationMode`, `getLanguageCode`,
`getLocalizationFolder`, `setSystemSettings`, `watchTime`, `getElapsedTime`,
`getCycleTime`, `getFPS`, `resetConsole`, `saveScreenShot`,
`createStateInvocation`, `setRandomNumberSeed`, `setGlobalCustomRenderer`,
`setMaxParameter`, `getWindowWidth`, `getWindowHeight`, `getSteamManager`,
`getModManager`, `getUserFileManager`, `getCustomizationOptionsManager`,
`getEventCommandIndex`, `appendBacklogCommand`, `changeInputDevice`,
`getInputDeviceType`, `getKeyBinding`, `setKeyBinding`, `getGamepadBinding`,
`setGamepadBinding`, `readTestFile` and `writeTestFile`. A row is added for one
of them only when a unit's call site gives it something to answer; the declared
shape is already in this reference.

**Closure evidence.** The gap is closed for the denominator itself; what stays
open is the row coverage of the 33 unexercised members. Delete this entry when
either every declared member has a row or the reference states that the copy's
exercised set is the scope.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Added the exercised inventory with the 98-member correction. | Declared total open; type library `FUNCDESC` decomposition not done. |
| 2026-12-06 | 06.8 decomposed the type library: 169 type infos, 131 `IRootItem` functions, `DENOMINATOR` = 131. | The 33 never-called members have no rows. |

## SATD-srpgstudio-root-open (narrowed 2026-12-13)

**M2 adjudication (2026-12-15): `unsupported`.** The five `Status::Open` rows
(`getDataEditor`, `getGlobalCustomRenderer`, `getObjectGenerator`,
`getResourceProfiler`, `getVideoManager`) refuse by name at
`host_api::call_root` naming `SATD-srpgstudio-root-open`; no guessed object is
answered and the refusal path stays (ledger rows `srpg-root-open-*`).

**Scope and current location.** The five remaining `Status::Open` rows of
[`ROOT_MEMBERS`](src/host_api.rs) (`call_root`) reserved for M2 tooling and
non-gameplay profiling/rendering modules. All M1 gameplay-critical members
are implemented and `Status::Handled`.

**Remaining work.** Five non-gameplay M2 rows stay `Open` with complete
type-library shapes:

```
    getDataEditor, getGlobalCustomRenderer, getObjectGenerator,
    getResourceProfiler, getVideoManager
```

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded 93 members whose contract the retail scripts leave open. | Every name above: argument shapes and result class unestablished. |
| 2026-12-06 | 06.8 established every shape from the type library and every value source from the handler bodies; 33 rows answer and 60 remain. | The five service families listed above. |
| 2026-12-10 | The title-menu leaf answered `endGame`: 64 answered, 34 open. | 34 Open rows. |
| 2026-12-12 | 05.1 audio slice answered `createEmptyHandle`, `createResourceHandle`, and `querySoundHandle` (66 Handled, 32 Open). | 32 Open rows. |
| 2026-12-13 | 05.5 implemented all 27 M1 gameplay-core `ROOT_MEMBERS` rows (`changeScene`, `closeMap`, `drawMapAll`, `drawCharChipHpGauge`, `drawCharChipStateIcon`, `drawCharChipSymbol`, `drawFadeLight`, `drawWavePanel`, `duplicateItem`, `endEventCommand`, `getAnimePreference`, `getBacklogCommand`, `getBacklogCommandCount`, `getChainEvent`, `getDefaultMessageLayout`, `getEventGenerator`, `getRestPreference`, `getStoryPreference`, `msg`, `queryAnime`, `queryCommand`, `queryGraphicsHandle`, `queryScreen`, `resetGame`, `resetVisualEventObject`, `setMousePos`, `startBackgroundChange`), leaving 93 Handled and 5 M2 Open. | `getDataEditor`, `getGlobalCustomRenderer`, `getObjectGenerator`, `getResourceProfiler`, `getVideoManager`. |

## SATD-srpgstudio-input-buttons (closed 2026-12-13)

**M2 adjudication (2026-12-15): `implemented`.** All twelve `InputType` ids map
onto CrySirror `InputFrame` button bitmasks (`src/adapter.rs::input_key_mask`)
and the pressed/held action and state queries are pinned by tests.

**Closure record.** `input_key_mask` in [`src/adapter.rs`](src/adapter.rs)
now maps all twelve `InputType` ids (`0..=11`: `LEFT`, `UP`, `RIGHT`, `DOWN`,
`BTN1`/`SELECT`, `BTN2`/`CANCEL`, `BTN3`/`OPTION`, `BTN4`/`OPTION2`,
`BTN5`/`L`, `BTN6`/`R`, `BTN7`/`SYSTEM`, `BTN8`/`START`) onto non-overlapping
CrySirror `InputFrame.buttons` bitmasks (`buttons::LEFT`, `UP`, `RIGHT`,
`DOWN`, `ENTER`, `ESCAPE`, `SHIFT`, `CTRL`, `PAGE_UP | KEY_Q`,
`PAGE_DOWN | KEY_E`, `TAB`, `BACKSPACE`).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | Recorded while answering the three action/state rows: ids `0..=5` bind the host word, `6..=11` answer false. | The id table above index 5 and the re-activation path. |
| 2026-12-13 | Closed in 05.5: all 12 `InputType` ids mapped onto CrySirror `buttons` bitmasks with unit tests covering pressed/held action and state queries. | None. |

## SATD-srpgstudio-base-data-lists

**M2 adjudication (2026-12-15): `unsupported`.** The unread member bodies and
record sources stay named refusals carrying `SATD-srpgstudio-base-data-lists`
(`BaseData.getDifficultyList().{getCollectionData,getCollectionDataFromId,exchangeUnit}`,
`BaseData.getPointShop().{getShopLayout,isShopDisplayable}`, `getListFromUnitGroup`,
the shop-layout name lookup); the empty class-201 and point-shop lists are the
measured state of this copy (no class-201 record run, point-shop blobs never
written).

**Scope and current location.** [`base_data`](src/script_js.rs)
(`root.getBaseData()`) and its list members. The affected behaviour is a
script reading one data-class list the port has not decoded.

**Remaining work.** The base-data object answers `getCommandLayoutList` from
the structurally addressed layout run. Two families it also answers are
placeholders. (1) `getDifficultyList` answers the empty class-201 container:
the title's new-game flow reaches it through
`DifficultyFlowEntry._createDifficultyArray`
(`scene\scene-title.js:663`, `getCount`/`getData(i)`/`isGlobalSwitchOn`).
The data class behind the list is located: `IScriptBaseData::getDifficultyList`
reads base-data cell `+0x3C` (`0x428530`, dispatch vtable `0x003C`), and the
section walker's loader (`0x494160`, called at `0x45CE85` with
`[0x503270]+0x1F8`) fills that cell with `loadDataList(0xC9)` — data class
**201**. The record grammar is decoded (loader `0x47B960`: index, one text,
class-`0xCA` sub-list; `0x47B9E0` at tag `0x524`: one word, a `0x30`-byte
block, the fixed `0x4747C0` `0x30`-byte block, one class-`0x9C6` list), and the
exhaustive record-grammar scan of the retail section finds no record run, so
`getCount` answers 0 and `getData`/`getDataFromId` answer null. What stays
open: the list's own section address (the base-data prefix loads and the
`0xE2` tail through `0x483F60` are unread, so no boundary anchors the cell),
the empty answer's risk on a copy
whose list carries records, and the three unread member bodies
(`getCollectionData`, `getCollectionDataFromId`, `exchangeUnit`, which fail by
name). (2) `getPointShop` answers an `IScriptShopData` object whose
`getShopItemArray`/`getInventoryNumberArray` are empty arrays: the member is
40 of the interface (vtable entry 48, implementation `0x428D60`), it wraps the
static class-`0xE1` record `0x5105A0` (ctor `0x47C850`, loader `0x47C8B0`), and
that record lives in the zero-filled tail of `.data` with only its ctor as a
writer — the ctor clears `+0x10..+0x38` and copies project `+0x438`/`+0x430`
into `+0x20`/`+0x24`, so the item and inventory blobs `+0x18`/`+0x1C` stay
zero on this copy. `getShopLayout` (`0x42D9E0`) and `isShopDisplayable`
(`0x43E590`) stay named stops. What stays open there: the blobs' element
conversion (`0x41E940` with class `0x2328`/`0x2329` plus `[0x4C5284]`), the
layout wrapper, and a copy whose blobs carry data. (3) The five dictionary
lists (`getRecollectionEventList`, `getCharacterDictionaryList`,
`getWordDictionaryList`, `getGalleryDictionaryList`,
`getMediaDictionaryList`) answer an empty list because their tables are not
decoded either; `ExtraControl.isLaunchable` then skips the title's EXTRA item
where the retail data would show it. The class loaders that fill these lists
(the `0x45CE5A` chain before the project block,
`SATD-srpgstudio-project-config`) are not read.

**Closure evidence.** Anchor the class-201 list's section address (decode the
byte grammar of the list around it in `0x494160`, or of the `0x494460` chain
that ends at the project block), read the three unread member bodies, and
carry a copy whose list has records through one record's fields; read the
point-shop blobs' conversion and the layout/displayable bodies; then decode
the dictionary data classes and delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | The fill/draw-chain leaf recorded it while taking the interactive title through `NewGame`: `getDifficultyList` was an absent member (the call surfaced as a bare script `TypeError`), so it now refuses by name. | The difficulty and dictionary data classes. |
| 2026-12-08 | Located the difficulty data class: dispatch vtable `0x003C`, implementation `0x428530`, loader `0x494160` → `loadDataList(0xC9)` into cell `+0x3C`; class 201's record loader `0x47B960` reads a text and a class-0xCA sub-list, and a test pins the named refusal. | The `IScriptDifficulty` field mapping, the class-201 list's section address, and the dictionary classes. |
| 2026-12-08 | The scene-table leaf completed the class-0xCA grammar (fixed `0x4747C0` block at tag `0x524`, `0x9C6` id list) and re-ran the record-grammar scan over the whole section: no class-201 record run, so the list answers the empty container (`getCount` 0, `getData`/`getDataFromId` null; test `srpg_base_data_difficulty_list_answers_empty`). The retail title's stop moves to `SceneController.initializeMetaSession`; the section address, the record-carrying-copy risk and the three unread bodies remain. | The class-201 section address, the three unread member bodies, the dictionary classes. |
| 2026-12-09 | The meta-session leaf answered `initializeMetaSession`, so the title's next stop is this object: `getPointShop` (declared beside `getMapColorList`/`getClearPointType`) now refuses by name (test `srpg_base_data_point_shop_refuses_by_member`) instead of surfacing as a bare script `TypeError`. | The point-shop record table and `getShopItemArray`, plus the list debts above. |
| 2026-12-09 | The point-shop leaf calibrated the interface's slots (member = vtable entry − 8; `getDifficultyList` 7 → entry 15 confirms it), located `getPointShop` (member 40 → entry 48 → `0x428D60`), decoded its record (class `0xE1`, ctor `0x47C850`, loader `0x47C8B0`) and proved the item/inventory blobs are never written, so the shop answers empty arrays (test `srpg_base_data_point_shop_answers_the_empty_shop`; retail prints `P2A-SHOP items=0 inventory=0`). `getShopLayout`/`isShopDisplayable` remain named stops. | The blobs' element conversion, the layout wrapper, `isShopDisplayable`, plus the list debts above. |

## SATD-srpgstudio-scene-table

**M2 adjudication (2026-12-15): `unsupported`.** The remaining session entry
points (`startNewMap`, `completeGame`, ...) and the rest-scene branch fail by
name naming `SATD-srpgstudio-scene-table`; `getSceneBackgroundImage` answers the
native null branch, and `newGame`'s map branch runs over the 169-record
`src/map_list.rs` walk.

**Scope and current location.** [`scene_controller`](src/script_js.rs)
(`root.getSceneController()`), the `getSceneBackgroundImage` answer and the
session entry points (`newGame`, `startNewMap`, `completeGame`, ...) other
than `initializeMetaSession`, which fail by name. The affected behaviour is
the stock `NewGame` flow calling the controller after the difficulty step.

**Remaining work.** The controller interface is `[0x5032A0]` (handler
`0x426540`, AddRef'd). The interface has 16 members in type-library order
(wrapper vtable `0x4DFFA8` slots 7..22); member 0 `initializeMetaSession` is
now answered behind the title gate (see
`SATD-srpgstudio-meta-session-tables` for its unread tables). Member 1
`newGame` (`0x438F80` → `0x416530`) reads `[0x503270]+0x374` into
`[0x502FB4]+0x56FA4`, then forks on `[0x503270]+0x37C`: non-zero sets
`+0x56FA8` = 2 and pushes the rest scene (6); zero prepares the start map
(`0x418A50` → `0x45A730` over the project map list at `+0xA0` → `0x418E00`)
and pushes the battle-setup scene (3). Both branches call `0x46EF50(scene,
-1)`. This copy's project block reads `[0, 0, 1, 0, 0]`, so it takes the map
branch and the member stops by name at the map record table, before any scene
push (the native order prepares the map first). `getSceneBackgroundImage`
answers null (the stock null branch leaves the scroll background empty)
because the project scene table is not decoded. The tables most likely behind
it are now recorded: `0x494460`
(called at `0x49436F`, before the project texts; its `this` is the project
`+0x1F8` sub-block, so the cells below are sub-block relative) loads six
class-`0xD4` lists into `+0x7C..+0x90` (project `+0x274..+0x288`) at tag
`>= 0x3F5` (five at `0x3F4`, none below), a class-`0x196` list at `+0x94`
(project `+0x28C`), two class-`0xE3` lists at `+0x98` (project `+0x290`), a
class-`0x9C6` list at `+0xA0` (project `+0x298`, not the map list at project
`+0xA0`) and a class-`0xDD` list at `+0xA4` (project `+0x29C`); the class-`0xD4`
record (`0x482530`) is two words, two texts, three words. The reader that picks a
`0xD4` cell per scene type is not read, so whether these six lists are the
scene table is unestablished.

**Closure evidence.** Read `getSceneBackgroundImage`'s implementation, confirm
or refute the six-`0xD4` mapping, answer the background per scene type, decode
the class-`0` placement record `0x475940` so the map list walks past its first
record (the walk itself, the count `169` and the six sub-list classes are
implemented in [`map_list`](src/map_list.rs)), then the preparation
`0x480260`/`0x480370`/`0x47F270`/`0x418E00`, and the rest-area tables of the
`+0x37C` branch; delete this entry when the stock `NewGame` reaches the first
scene frame.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-08 | Registered while the class-201 leaf left `initializeMetaSession` as the new `NewGame` stop; recorded the `0x494460` table run (six `0xD4` cells at `+0x7C`, their record grammar) as the scene-table candidates. | The `getSceneBackgroundImage` reader, the `initializeMetaSession` session tables. |
| 2026-12-09 | The meta-session leaf decoded the interface (16 members, type-library order) and answered `initializeMetaSession` behind the title gate; `newGame`'s cells (`+0x374`/`+0x37C` → `+0x56FA4`/`+0x56FA8`, scene 6 or 3) are recorded but unread. | The `getSceneBackgroundImage` reader, `newGame`'s scene tables. |
| 2026-12-09 | The point-shop leaf decoded `newGame`'s fork and corrected the scene numbers (6 = `SceneType.REST`, 3 = `SceneType.BATTLESETUP`), read the project tail words (this copy `+0x374` = 1, `+0x37C` = 0 → map branch) and named the stop at the map preparation (`0x418A50`, project map list `+0xA0`), so the member no longer refuses for an unnamed reason (test `srpg_scene_controller_new_game_names_the_branch_the_project_selects`). | The map record table and its preparation chain, the rest-scene branch, the `getSceneBackgroundImage` reader. |
| 2026-12-09 | The map-list leaf decoded the list's carrier and record grammar: project `+0xA0` is a class-`0x190` `loadDataList` (`0x494CE0` → `0x48F120`, container `0x45D7C0`, record factory case `0x48D7D7` = `0x320` bytes / ctor `0x47F270` / vtable `0x4E1350`, record loader `0x47FA80`: index `+8`, width `+0x20`, height `+0x24`, name `+0x18`, the two `w*h*4` arrays and the six sub-lists), and corrected the `0x494460` cell table to sub-block offsets (its `+0xA0` is project `+0x298`, not the map list). Two scans of this copy's 21,919,990-byte section find no class-`0x190` run (639 count-shaped starts, longest 6 records; 464 prefix-shaped sites, longest id chain 3, all event data), so the count is unread, not zero, and `BaseData.getMapList` fails by name (`P2A-MAP count=unread`, test `srpg_base_data_map_list_refuses_by_name`). | The `0x45CCC0`/`0x45CE5A` framing walk that addresses the project block, the class-`0` loader `0x475940`, the `0xCE` record `0x482690`, the lazy tables `0x480260`/`0x480370`. |
| 2026-12-10 | The framing-walk leaf decoded the block's address: `reader+0x60` is container header `+0x14` (`0x45C84C..0x45C856`), so the project block starts at the section's hand-off cursor and the map list is the first list there — `0x14`, count **169**, record 1 index `149`, `20x15`, name `新規マップ`, sub-lists `3/0/0/1/0/2` (`src/map_list.rs`, `P2A-MAP count=169 walked=0`; retail test `srpg_map_list_real_copy_measures_the_count`). The walk stops at the class-`0` placement records. | The class-`0` loader `0x475940` and its `0x9C6`/`0x1F4`/`0x194`/`0x2710`/`0xD3`/`0x9CC` lists, the lazy tables `0x480260`/`0x480370`, the rest-scene branch. |
| 2026-12-10 | The scene-3 leaf closed this entry's controller scope: `newGame`'s map branch runs end to end (lookup → install → stack top 3 → `0x46EF50(3, -1)`), so the controller no longer stops and the `NewGame` path now stops inside the scene it enters. The remaining controller work is the rest-scene branch and `getSceneBackgroundImage`. | The `getSceneBackgroundImage` reader, the rest-scene branch. |
| 2026-12-12 | The battle-map batch closed the map list and the map object: the 169-record walk keeps every sub-list, the six event lists, the reinforcement/forced-sortie/local-switch/shop/aggregation cells and the project map-colour table, `BaseData.getMapList` answers `getCount`/`getData`/`getDataFromId` over the walked records, and `session.getCurrentMapInfo` answers the whole `IScriptMapInfo` table over the installed record (including the per-map `custom` text evaluated the way `0x480260` does). The map chip, grid and unit draws are wired to the record's cells. | The `getSceneBackgroundImage` reader, the rest-scene branch. |

## SATD-srpgstudio-battle-frame

**M2 adjudication (2026-12-15): `unsupported`.** The frame-level residue is the
ADR 0105 boundary: the screen fade (`draw::screen_effect`) and
`root.drawAsyncEventData` are state-only/no-op roots with no `Visual` variant;
`IScriptUnit.getParamValue` answers the decoded class parameter tables
(`src/class_list.rs`) and `joinGuestUnit` is tracked as a session flag. The
`host_api.rs` rows stay `Handled`.

**Scope and current location.** The frame-level work the closed map-list,
map-info and battle-setup entries left behind: `session.joinGuestUnit`
(`0x43DAB0`, five arguments, indexes the map by `y*width+x`), the async event
object at `session+0x56F68` behind `0x426810` (the draw layer reset, the two
`0x448FB0` calls and the optional blend), the screen effect's per-frame fill
(`setEffectAllRange(true)` arms alpha 255 / range `ALL`; the port stores both
words) and the class parameter table behind `IScriptUnit.getClass`
([`class_list`](src/class_list.rs), `SATD-srpgstudio-class-list`).

**What is measured.** The map list, the record's six sub-lists and tail, the
six event lists, the map object's `IScriptMapInfo` members, the chip/grid/unit
draw inputs and the map-colour table are decoded and tested (2026-12-12). The
frame driver runs the entry chain and its draw layers; what remains is the
guest-join mutation, the async object's own drawing, the effect fill and the
class record's parameter table.

**Closure evidence.** Decode each cell and getter, run the stock `NewGame`
through a drawn battle frame (guest join, fade and a unit sprite in the draw
list), then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-12 | Registered when the map-list/map-info/battle-setup entries closed: the record decode, `BaseData.getMapList`, the full `IScriptMapInfo` table and the map chip/grid/unit draws are in place. | `joinGuestUnit`, the async event object `session+0x56F68` behind `0x426810`, the screen-effect fill, the class parameter table. |

## SATD-srpgstudio-meta-session-tables

**M2 adjudication (2026-12-15): `implemented`.** `initializeMetaSession` stores
the difficulty behind the title gate and clears elapsed play time
(`script_js::initialize_meta_session`, `save::clear_elapsed`), pinned by
`tests/host_api.rs::srpg_scene_controller_initialize_meta_session_takes_the_title_gate`;
the unread native reset tables leave the same new-session defaults on a fresh
title run.

**Scope and current location.** The tables `0x416360` (the body behind
`SceneController.initializeMetaSession`, handler `0x438F50`) resets and
rebuilds, in [`scene_controller`](src/script_js.rs) /
[`initialize_meta_session`](src/script_js.rs) and
[`meta_session`](src/adapter.rs). The affected behaviour is a new game whose
meta-session state the native side initialises before `newGame`.

**Remaining work.** The answered part is the difficulty selection: `0x416360`
stores the difficulty's id at `[0x502FB4]+4`, which
`MetaSession.getDifficulty` (`0x425080`) matches against the runtime
difficulty records at `[0x503270]+0x230` (record id `+8`, cached wrapper
`+0x34`, unmatched id falls back to the first record). The unread part:
`0x416B70` called with `[0x503270]+0x36C`, the `+0x384` list whose nodes'
`+0xC` selects class-201 records to copy into the `[0x502FB4]+0x1FC` runtime
list (`+8` id, `+0x184` option bits, `0x41E1D0(..., 2)`), the clear of the
`[0x502FB4]+0x571EC` vector (`0x496A80`), the emptied list at
`[0x502FB4]+0x57140` and the zeroed `[0x503178]`. Their script-visible effect
is not decoded, so the port stores the selection and leaves the rest of its
meta-session state as it stands (a fresh title run has the same new-session
defaults); it answers the stored selection (null on this copy) where the
native id-0 fallback would answer the runtime record table's first entry.

**Closure evidence.** Decode `0x416B70` and the `+0x384` record fields, then
the `+0x1FC`/`0x571EC`/`0x57140`/`[0x503178]` cells; carry one retail
`initializeMetaSession(null)` run whose meta-session reads match the native
records; delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-09 | Registered while answering `initializeMetaSession`: the difficulty id store is implemented, the session rebuild/reset tables are recorded but unread. | `0x416B70`, the `+0x384`/`+0x1FC` records, the `0x571EC`/`0x57140`/`[0x503178]` resets. |

## SATD-srpgstudio-project-fields

**M2 adjudication (2026-12-15): `unsupported`.** The eleven
`Dependency::ProjectRecord` rows answer the documented zeroed-record values
(`src/adapter.rs::Project`), never a guessed non-zero value; a native save body
is refused by name on the zero project fingerprint (`src/save.rs`, naming
`SATD-srpgstudio-project-fields`); `game.ini` reads only
`ScriptErrorTerminate`; `drawMapGrid` refuses by name.

**Scope and current location.** `Project` and `Session::new` in
[`src/adapter.rs`](src/adapter.rs), and the rows of
[`ROOT_MEMBERS`](src/host_api.rs) whose `Dependency` is
`Dependency::ProjectRecord`.

**Remaining work.** Eleven members read the project record through
`[0x503270]+offset` (large-face `+0x6B0`/`+0x6B4`/`+0x6B8`, message black-out
`+0x6C4`, fixed window `+0x6C8`, character chip `+0x6F8`/`+0x6FC`, icon
`+0x700`/`+0x704`, map chip `+0x708`/`+0x70C`) and one reads its opening-skip
flag at `+0x5F4` behind the console gate. The record itself is not decoded: it
lives in the addressed bulk of `data.dts`, whose per-record transform 06.2
recovered but whose record layout is unread. The port therefore answers the
value a zeroed record would hold, so a copy whose project sets, say, a 32-pixel
character chip is answered `0` until the record is decoded. The same gate
applies to the session flags whose source is `game.ini` (`isTestPlay`) and to
the engine-object flags (`isHighPerfMode`, `isAbsoluteHit`, `getAppScreenMode`).

**Closure evidence.** Decode the project record, fill `Project` from it, record
the run in [the validation notes](../../docs/validation/srpgstudio.md), and
delete this entry. The rows themselves do not change: they already read the
field, so the fix is one decode and no row edit.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | 06.8 added the project-record fields the handlers address and answers them from a zeroed record. | The record layout and the values of one real copy. |

## SATD-srpgstudio-hook-save (closed 2026-12-12)

**M2 adjudication (2026-12-15): `implemented`.** The `Save` row is
`Status::Handled`, `script_js::call_script_call_save` dispatches
`ScriptCall_Save(path)` before the slot write, and
`tests/host_api.rs::srpg_hook_call_enforces_declared_parameter_count` pins the
one-argument shape.

**Scope and current location.** The `Save` row of [`HOOKS`](src/host_api.rs) and
`call_hook`. The affected behaviour is the engine calling `ScriptCall_Save`.

**Closed 2026-12-12.** The `.rdata` hook list names 27 `ScriptCall_*` globals,
and `executive\executive-scriptcall.js` declares 26 of them with their
parameter lists. `ScriptCall_Save` is declared by none of the 255 units, so the
row was `Open` with the argument shape unestablished.

**Closure.** The native call site that passes the save payload is read
(`0x416DF0`, above): it dispatches the global with one argument, the path built
by `0x41A5A0` (`lea ecx,[ebp-4]` at `0x416E18`), and ignores the result
(`0x416E2A` skips only the post-call on a negative return). The row therefore
declares `path` with `ResultClass::Undefined` and `Status::Handled`, and
`script_js::call_script_call_save` performs the dispatch before the slot or
interruption record is written.
`tests/host_api.rs::srpg_hook_call_enforces_declared_parameter_count` pins the
one-argument shape and the named refusal of a missing path.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the one hook without a script-side declaration. | Argument shape and result class of `ScriptCall_Save`. |
| 2026-12-12 | Closed: `0x416DF0` dispatches `ScriptCall_Save(path)` with one argument and ignores the result; the row is `Handled` and the save members call it. | None. |

## SATD-srpgstudio-event-params (narrowed 2026-12-12)

**M2 adjudication (2026-12-15): `unsupported`.** The six unread map-walker
command classes (`UnitMove`, `UnitInfoChange`, `MapInfoChange`,
`UnitCapacityChange`, `UnitAllCommand`, `PositionChoose`) and the undecoded
condition/recollection structures fail by name naming
`SATD-srpgstudio-event-params` (`src/event.rs::command_class`,
`src/script_js.rs` refusals); the core command catalogue and machine stay
decoded and pinned.

**Scope and current location.** [`event.rs`](src/event.rs): `COMMAND_CLASSES`,
`command_class`, `decode_record_list` and `SATD_EVENT_PARAMS`.

**Remaining work.** Core gameplay command classes (`MessageShow`, `MessageErase`,
`MessageTerop`, `StillMessage`, `MessageScroll`, `MessageTitle`, `InfoWindow`,
`ChoiceShow` including its `0xD5` item list, `ScreenScroll`, `BackgroundChange`,
`MusicPlay`/`MusicStop`/`SoundPlay`/`SoundStop`/`VideoPlay`, `SwitchAction`,
`SceneChange`, `VictoryMap`, `SaveCall`, `ScriptExecute` and the 36-type
`ICommand*` wrapper table in `script_js.rs`) are decoded and verified against
`game.exe`. Only the six unread map-walker-priced classes (`UnitMove`,
`UnitInfoChange`, `MapInfoChange`, `UnitCapacityChange`, `UnitAllCommand`,
`PositionChoose`) remain deferred to M2 and fail visibly by name.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the 32-class cycle and the parameter access path. | Per-class parameter layout inside the data record. |
| 2026-12-06 | Published five record layouts (`load` addresses and field orders) and the factory's case spans; every other id now fails by name with its type and offset. | Type `0`, the ids without a read `load`, the tail of `ChoiceShow`, and `MessageErase`'s cycle. |
| 2026-12-06 | 06.9 added `MessageShow` (0) and `MessageTerop` (2) layouts and the `MessageShow` wrapper accessors; the factory address was corrected to `0x4857E0`. | The ids without a read `load`, `ChoiceShow`'s tail, the other wrapper interfaces, and `MessageErase`'s cycle. |
| 2026-12-12 | The opening-element batch hit a map-record page whose command type `0x579` is built by the same factory (`0x486B80`: three words) but has no read script class/cycle for the event container, so `startEvent` refuses by name with this id instead of claiming the page ran. | The spans above, including the `0x578`..`0x57C` wrapper and cycle. |
| 2026-12-12 | 05.4 decoded the full M1 gameplay command catalogue (`ChoiceShow` `0xD5` list, `MessageTitle` `0x486AF0` corrected layout, screen/audio/switch/scene/victory/script commands and 36-type `ICommand*` wrappers). | Six unread M2 classes (`UnitMove`/`UnitInfoChange`/`MapInfoChange`/`UnitCapacityChange`/`UnitAllCommand`/`PositionChoose`). |

## SATD-srpgstudio-event-container (closed 2026-12-06)

**M2 adjudication (2026-12-15): `implemented`.** The page/record container and
the `MessageShow` record decode; `tests/event.rs` pins the closure record and
the located pages.

**Closure record.** This entry is closed; it stays as the record of what closed
it. 06.9 read the container in `game.exe`: a page is data class 501 (`0x1F5`,
`load` `0x48A760`), a command record is data class 502 (`0x1F6`, `load`
`0x4856D0`) and carries its command type at `+0xC` to the factory at `0x4857E0`,
so each record names its own class; an event record (`load` `0x489A20`) embeds
the page list at `+0x4C` and reads its name text at `+0x58` (`0x489FDE`), eight
bytes, then `+0x18` (the event name) and `+0x1C`. The port reads that grammar in
[`src/event.rs`](src/event.rs) and runs the first page the section yields; the
retail copy reaches its first frame with a real `MessageShow` record. The
`parked` diagnostics field and the constant are gone. Evidence, with commands
and output, is in [the validation notes](../../docs/validation/srpgstudio.md);
the accessor table is in
[the developer reference](../../docs/native-api/srpgstudio.md#069-the-event-container-and-the-command-object).

**Successors.** Three residuals are separate entries: the page-list locator scans
for the first structurally valid list because the fixed sequence of data-class
lists before it (`0x45CE5A` onward) is not decoded
([`SATD-srpgstudio-event-loader-sequence`](#satd-srpgstudio-event-loader-sequence)),
the wrapper interfaces other than `MessageShow`'s are unread
([`SATD-srpgstudio-event-params`](#satd-srpgstudio-event-params)), and the
port answers each record's cycle boundary without evaluating its class body
([`SATD-srpgstudio-event-command-body`](#satd-srpgstudio-event-command-body)).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the boundary while implementing the port: the session boots and parks, and says so once instead of pretending to run. | The whole driver: record layout, command instances, hook order, input consumption. |
| 2026-12-06 | Narrowed it: the data section decrypts through the port, its key copy is checked, the record grammar and five command layouts are decoded, and the frame machine runs; the boundary is now the list-to-class container and the command object. | The container that orders the lists, and `root.getEventCommandObject()`'s answers. |
| 2026-12-06 | Closed by 06.9: the page/record container and the `MessageShow` wrapper were read, a real record reaches a frame boundary, and the session no longer parks. | None in this entry; the two residuals are the successor entries above. |

## SATD-srpgstudio-event-loader-sequence

**M2 adjudication (2026-12-15): `implemented`.** `event::locate_page_list` scans
to the first structurally complete page list and boot addresses its opening
record; `tests/event.rs` pins the located pages on the retail copy. The
residual is proof of the engine's first page only.

**Scope and current location.** `locate_page_list` in
[`src/event.rs`](src/event.rs) and `SrpgVm::locate_events` in
[`src/adapter.rs`](src/adapter.rs). The affected behaviour is which page list of
an installed copy the session addresses first.

**Remaining work.** The native loader reaches the event records through a fixed
sequence of data-class lists (`0x45CE5A` onward), and that sequence is not
decoded. The port therefore scans the section from the loaders' cursor and
accepts the first list whose pages, tagged command lists and event-record tail
all parse, with the following word in `1..=4096`. On the retail copy this lands
on a real event page and a real `MessageShow` record, but the port cannot yet
prove that the page is the one the engine would run first, and a section with a
structurally valid look-alike before the real list would misaddress it. The
scan also costs one pass over the 21.9 MB section at boot.

**Closure evidence.** Decode the loader's class sequence and its table offsets,
address the opening event by that sequence, and observe the same page as the
scan picks (or the difference) in
[the validation notes](../../docs/validation/srpgstudio.md). Then delete this
entry and the scan.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the scan as the port's stand-in for the loader sequence while closing the container entry. | The sequence `0x45CE5A` onward, the table offsets, and whether the first accepted list is the engine's first page. |

## SATD-srpgstudio-event-command-body (closed 2026-12-12)

**M2 adjudication (2026-12-15): `implemented`.** Command bodies evaluate into
typed `Effect` values consumed by `SrpgVm::apply_event_effect`; `tests/event.rs`
pins the machine.

**Closure record.** `Machine` in [`src/event.rs`](src/event.rs) now evaluates
the M1 gameplay event command bodies (messages, terop, still message, scroll,
title, info window, choices, self-switch updates, background changes, BGM/SE
playback and stop, scene transitions, save call and victory map) and yields
typed [`Effect`](src/event.rs) values that [`SrpgVm::apply_event_effect`](src/adapter.rs)
applies to the live session and media manager. `root.getEventCommandObject()`
in [`src/script_js.rs`](src/script_js.rs) exposes the 36-type `ICommand*`
wrapper table including indexed `ChoiceShow` accessors.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded while closing the container entry: the page runs, command bodies deferred. | Class-body evaluation, the hook calls it makes, and the effects behind them. |
| 2026-12-12 | Closed in 05.4: command bodies evaluate into typed `Effect` values consumed by `SrpgVm::apply_event_effect` and the 36-type `ICommand*` wrapper table is wired. | None for M1; the six unread M2 command layouts stay tracked in `SATD-srpgstudio-event-params`. |

## SATD-srpgstudio-random-number

**M2 adjudication (2026-12-15): `implemented`.** `adapter::Session::random`
mirrors handler `0x426F40` (`state * 0x343FD + 0x269EC3`,
`(state >> 16) & 0x7FFF`) from the fixed `STREAM_SEED`; `src/adapter.rs`'s
`root_surface_answers_the_established_members` pins the integer range. The
unobservable native seed stays a documented divergence.

**Scope and current location.** `SATD_RANDOM` and `Session::random` in
[`src/adapter.rs`](src/adapter.rs); the `getRandomNumber` row of
[`ROOT_MEMBERS`](src/host_api.rs). The affected behaviour is the value a script
receives from `root.getRandomNumber()`.

**Remaining work.** The step and the range are established: the handler at
`0x426F40` advances the state at `[0x503118]` with `state = state * 0x343FD +
0x269EC3` and answers `(state >> 16) & 0x7FFF`, which is the C library's
linear congruential generator followed by the usual high-bit mask, so the answer
is an integer in `[0, 32767]`. What is still open is the *seed*: the state field
is zero-filled at load and this copy's first call was not observed, so whether
the engine seeds it (and from what) is not established. The port starts the same
field at a fixed seed so a run is reproducible; a script that compares a value
across two runs, or that depends on the engine's own first draw, will differ
until the seed source is read.

**Closure evidence.** Read the native seeding path — whether `srand` is called
and with what argument — start the port's `stream` from the same value, and
record the observed distribution in
[the validation notes](../../docs/validation/srpgstudio.md). Then delete this
entry. The step itself needs no change: it already mirrors the handler.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the fixed-seed `[0, 1)` answer while wiring the five answering members. | Range, seed source and distribution of the native stream. |
| 2026-12-06 | 06.8 read the handler: the step is the C `rand()` LCG and the answer is an integer in `[0, 32767]`; the port now mirrors the step. | The seed source, and so the first value of a run. |

## SATD-srpgstudio-game-area

**M2 adjudication (2026-12-15): `host-substitute`.** The game area is supplied
by the CrySirror host presenter through the launch plan canvas
(`crysirror_launch::detect::srpgstudio::GAME_AREA`) and `adapter::Config::screen`,
which `root.getGameAreaWidth`/`getGameAreaHeight` answer (`640x480` pinned by
`src/adapter.rs` `root_surface_answers_the_established_members`); the unread
project size record stays a documented placeholder.

**Scope and current location.** `GAME_AREA` in
[`crates/crysirror-launch/src/detect/srpgstudio.rs`](../../crates/crysirror-launch/src/detect/srpgstudio.rs)
and `Config::screen` in [`src/adapter.rs`](src/adapter.rs). The affected behaviour
is the game area the host presents and the value `root.getGameAreaWidth()` /
`root.getGameAreaHeight()` answer.

**Remaining work.** The project's own size record sits inside the encrypted
`data.dts` bulk whose record layout is unread, so the launch plan carries a
placeholder `640×480` and the port answers the same value. Nothing renders yet,
so the value only sizes the window; a copy with another project size would be
presented at the wrong shape once frames exist.

**Closure evidence.** Decode the project record that carries the game area, have
`detect` write that value into both the plan's `canvas` and the client config,
and observe the host presenting it on a real copy. Then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-06 | Recorded the placeholder while adding detection and the port. | The project record's location and value. |

## SATD-srpgstudio-project-config

**M2 adjudication (2026-12-15): `implemented`.** `project::decode_project_config`
decodes the six texts, the `ConfigInfo` numeric block and the 41-word
`UserExtension` run, and the `getConfigInfo`/`getUserExtension` rows answer
(`tests/host_api.rs` pins options, maxima, parameters, battle values and the
bound refusal); the three listed boundaries stay bounded refusals naming
`SATD-srpgstudio-project-config` (ambiguous segment, `isUnitCommandMovable`,
option index outside `0..=7`).

**Scope and current location.** [`src/project.rs`](src/project.rs)
(`decode_project_config`), the `SATD-srpgstudio-project-config` id, and the two
rows `getConfigInfo`/`getUserExtension` of [`src/host_api.rs`](src/host_api.rs),
which 06.11b answers from the block while these boundaries stay open. The
affected behaviour is the project-config block the two interfaces read.

**Remaining work.** The block itself is decoded: six texts, the `ConfigInfo`
numeric block (8 options, 7 max values, 11 max parameters, 4 battle values,
resolution index) and the 41-word `UserExtension` run, with the gate defaults of
`0x483540`. Three boundaries stay open:

* **The class lists before the block are not decoded.** The native walk
  (`0x45CE5A`) crosses ≈21.5 MB of map/unit/class/tables `load` bodies before the
  project texts (retail block at section `0x148432E` of 21,919,990 bytes). The
  port addresses the block by its own grammar and requires exactly one
  structurally complete candidate; a copy with a second complete segment fails
  by name instead of being misaddressed. Decoding the earlier data classes would
  replace the locator with the native cursor walk and let the page/command-layout
  scans go too.
* **The unnamed words.** `+0x398`, `+0x3C0`, `+0x3EC`, `+0x410`, `+0x414`,
  `+0x418`, `+0x41C`, `+0x420`, `+0x424`, `+0x428` carry no named getter (design
  ❓7) and are answered by index only; the `+0x36C` structure and the
  `0x195`/`0x1FE` lists are walked (their record sizes are established) but their
  meanings are unread, as are the three text fields at `+0x2E4..+0x2EC`. The
  same walk is why `isUnitCommandMovable` stays Open per member: the member
  traverses the `+0x298` linked list (node `{next+4, key+0xC}`) that the
  `0x195` records fill, and the node key's meaning is unread (design ❓5), so
  the call fails by name instead of answering a guessed membership.
* **The unbounded option read.** `isGameOptionOn` (`0x429280`) tests
  `[project + idx*4 + 0x2F0]` with no bound, so an index above 7 reads adjacent
  project fields; the port answers the eight decoded option words and fails any
  index outside `0..=7` by name (design ❓4). This is a documented divergence
  from the native read, not a default value.

**Closure evidence.** Decode the preceding data-class `load` bodies, address the
block at the loader's own cursor on a retail copy and observe the same six texts
and numeric words in [the validation notes](../../docs/validation/srpgstudio.md);
name the unnamed words from their getters or the editor's data classes; read the
`+0x298` node key and answer `isUnitCommandMovable` from the decoded list. Then
delete this entry (the locator, the scan bounds and the residual notes at once).

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | 06.11a decoded the block and recorded the write points; the locator and the unnamed words stay open. | The 0x45CE5A prefix classes and the unnamed extension words. |
| 2026-12-07 | 06.11b published the two interface objects: every declared member answers from the block except `isUnitCommandMovable` (the `+0x298` list), and an option index outside 0..=7 fails by name. | The prefix classes, the unnamed words, the `+0x298` node key and the unbounded option read. |

## SATD-srpgstudio-project-ui (closed 2026-12-13)

**M2 adjudication (2026-12-15): `implemented`.** Closed 2026-12-13: dialogue
and menu window frames (`src/draw.rs` `draw_message_window`/`draw_menu_window`/
`draw_window_frame`), `TextUI.getFont`/`getUIImage`, `Picture` stretch/parts and
`root.getDefaultMessageLayout` are wired; stale references are adjudicated here.

**Closure record.** Dialogue message boxes (`DrawState::draw_message_window`),
menu/settings frames (`DrawState::draw_menu_window` / `draw_window_frame`),
`GraphicsManager.drawWindowFrame`, `TextUI` (`getColor`/`getFont`/`getUIImage`),
`Picture` UI rendering (`draw`/`drawStretch`/`drawParts`/`drawStretchParts`),
and `root.getDefaultMessageLayout` are now wired end-to-end. Projects with
decoded UI/text-UI tables derive colours and resolve UI skin pictures against
`ProjectGraphics` (`null` natively when the graphics lists are empty), while
dialogue windows and resolved UI `Picture` draw calls render layered nine-slice
frames via the shared `Op::Fill` sprite path.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | The draw commit resolves each text face against the host font library (unpublished name → host `default` + appended log; no font library → named failure); anchors in `tests/title.rs`. | The `getFont` handler, the project font list and the picture/image mappings. |
| 2026-12-07 | The graphics-list leaf decoded the class-`0x12E` record grammar and the project constructor's fifteen-list selector arrays; `queryUI` returns null when the searched list has no record (the selector-1 array never carries any), so the retail title no longer stops at `menu_selectCursor`. | The resolved-record picture: `runtime.rts` set-A division measure/draw (`SATD-srpgstudio-project-graphics`); the text-UI font/image references. |
| 2026-12-13 | Closed in 05.5: wired `WindowSkinStyle`, layered nine-slice window/dialogue frame rendering (`draw_message_window`, `draw_menu_window`, `draw_window_frame`), `TextUI.getFont`/`getUIImage`, `Picture` stretch/parts drawing, and `root.getDefaultMessageLayout`. | None; native `runtime.rts` pixel unpacking stays tracked in `SATD-srpgstudio-project-graphics`. |

## SATD-srpgstudio-project-graphics

**M2 adjudication (2026-12-15): `unsupported`.** The class-`0x12E` graphics
lists decode (`project::decode_project_graphics`, `tests/project.rs` pins the
records) and `queryUI` resolves the record name; the resolved picture's
measure/draw members fail by name carrying `SATD-srpgstudio-project-graphics`
until the `runtime.rts` division is measured (`src/adapter.rs::query_ui`).

**Scope and current location.** [`src/project.rs`](src/project.rs)
([`decode_project_graphics`]), [`src/draw.rs`](src/draw.rs)
([`graphics_picture`]) and the `queryUI` row of
[`ROOT_MEMBERS`](src/host_api.rs).

**Resolved.** The graphics lists (`project+0x520`/`+0x55C`, class `0x12E`) are
decoded by the class loader's grammar (`count`, then `{id, kind, name,
category}`). The project constructor (`0x45E140`) builds fifteen lists per
selector; the section loader (`0x495250`, and the older chain at `0x45CF90`)
fills the selector-0 array from consecutive section lists, and no writer fills
the selector-1 array (the only static reference besides the resolver is the
constructor's zero loop at `0x492048`), so `0x48E740` answers null for every
selector-1 record. The retail `menu_selectCursor` record
(`{id 3, image 0, graphics 0x10000, group 10}`) therefore answers null
natively. The record's picture mapping is decoded too: `category` (`+0x24`)
indexes the sixteen `runtime.rts` set-A name lists (`[0x5030B0 + category*4]`,
verified against the retail pool's sixteen slots and names), the record name
(`+0xC`) is the pool record key, and `kind` (`+0x10`) selects `png`/`jpg`/
`bmp`/`mas` (`0x4E0D60..0x4E0D78`).

**Remaining work.** A resolved record builds a picture object whose `getName`
answers the record name, but the referenced `runtime.rts` division is not
measured or decoded, so `getWidth`/`getHeight`/`draw`/`drawStretch` fail by
name. Closing the entry requires reading the set-A pool division for the
matched record (the shared media layer already classifies the payload), its
pixel measure, and the asset path the host resolves; then the members answer
like the native wrapper (`0x423CB0`, object `0x463400`).

**Closure evidence.** A copy (or fixture) whose section carries the fifteen
class-`0x12E` lists resolves a selector-0 record to a picture whose name,
width, height and drawn sprite match the pool division; a selector-1 record
still answers null. Then delete this entry.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-07 | Decoded the class-`0x12E` lists, the constructor arrays and the pool name/category mapping; `queryUI` returns null on an empty-list search and a named picture on a resolved record. | The runtime pool division's measure, decode and host asset path. |

## SATD-srpgstudio-save-format (closed 2026-12-12)

**M2 adjudication (2026-12-15): `implemented`.** All fourteen
`IScriptLoadSaveManager` members answer over the client's Save mount with the
native `SAVS` header and the port's `PSV1` record; native body layers are
refused by name (`srpg_save_native_body_is_refused_by_name`).

**Scope and former location.** [`script_js::load_save_manager`](src/script_js.rs)
and the `LoadSaveManager` rows. The twelve file/folder members (`saveFile`,
`loadFile`, the interruption-file family, the two sync scans and the info
members) originally failed by name with this id, while `getSaveFileCount`
answered the session's cached count (0 on a launch that read none) and
`setTemporaryInterruptionData` answered through
[`save`](src/save.rs) — it gates on the savable scene types and the
`game.ini` `[game] ScriptErrorTerminate` switch (`0x446A40..0x446A66`; this
copy's zero key closes the native serialization, a no-op either way) and, when
the gate opens, stores the port's `Checkpoint` prefix stream in the session
cells (`[0x502FB4]+0x2C8`/`+0x2CC`). The affected behaviour is the native
load/save manager (`root.getLoadSaveManager`, handler `0x4267C0` →
`[0x5032F4]`) and the save format behind it. The native-api reference's
`save:save%02d.sav` row carried the same id.

**Recovered 2026-12-09 (read-only static probe; see
[the native-api section](../../docs/native-api/srpgstudio.md#the-save-manager-and-its-temporary-interruption-data-2026-12-09)).**
The manager is a 12-byte object (vtable `0x4DE398`) whose fourteen
`IScriptLoadSaveManager` members sit at vtable indices 7..20; the type library
declares them with their argument lists. The format is one writer/reader pair:
`0x416EC0` serializes, `0x4171C0` parses. A stream starts with a 0x28-byte
header — ASCII `SAVS`, the project's first 16 bytes as a fingerprint, 16 bytes
from session `+0x571EC`, and `u32 0x524` (the 1.316 version; the reader's
minimum is `0x455`) — then the map id, the map record's id and UTF-16 name, the
0x190-byte table at session `+0x18`, and four groups of lists (`+0x1FC`/
`+0x200`, `+0x224..+0x238`, `+0x240`, `+0x294..+0x2B0`). The custom-object
argument is stored as the script engine's `uneval` text and re-parsed with
`sys_getObjectFromString` on restore, which invokes `ScriptCall_Retry`.

`saveFile` (`0x446780`) writes `save%02d.sav`/`save%03d.sav` through
`0x416DF0` → `0x496C80`/`0x416EC0`/`0x496DC0`; `saveInterruptionFile`
(`0x4469B0`) writes `interruption.sav` the same way; `loadFile` (`0x446820`)
and `loadInterruptionFile` (`0x446B30`) read the same envelope through
`0x496D00` → `0x4171C0`. `setTemporaryInterruptionData` (`0x446A30`) is not a
file writer: it runs the same `0x416EC0` into a 0x3700000-byte session buffer
(`[0x502FB4]+0x2C8` length, `+0x2CC` data), which the script-error path
(`0x46E576..0x46E636`) hands back to `0x4171C0` after a MessageBox confirmation.
That is why the port keeps the member `Open`: the in-memory checkpoint carries
the save stream, so answering it needs the format.

**Closed 2026-12-12.** All fourteen `IScriptLoadSaveManager` members are
answered over the client's Save mount. The envelope keeps the native 0x28
header (`SAVS`, the project fingerprint, the 16-byte stamp, the `0x524` version
word with the `0x455` reader minimum and the fingerprint compare) and the body
is the port's `PSV1` record: map id and the map record (id, UTF-16 name), the
scene word, elapsed time, gold/bonus/turn count, the custom object as parsed
JSON, the variable/switch/environment tables, and the unit/party lists.
`saveFile`/`saveInterruptionFile` write `save%02d.sav`/`interruption.sav`
through a temp file and a no-replace rename with the atomic-replace fallback
(`save::commit`), and `0x416DF0`'s `ScriptCall_Save(path)` dispatch runs before
the write; `loadFile`/`loadInterruptionFile` read the record back and queue the
map/scene install; `getSaveFileCount`/`getSaveFileInfo`/
`getInterruptionFileInfo` answer the cached scan, a missing or corrupt file
answering the zeroed record, and the two sync members drop the cache and
rescan; `setTemporaryInterruptionData` keeps its scene/restart gate and stores
the same record in the interruption cell.

**Remaining scope.** The body layers this entry listed stay unread: the list
record grammar behind `0x4966D0` (`+0x1FC`/`+0x200`, the six `+0x224..+0x238`
lists, the eight `+0x294..+0x2B0` lists, `0x417830`), the 0x190-byte table at
session `+0x18`, the cells `[0x503178]`/`[0x503118]`/`[0x502FEC]`/`[0x502FF4]`
and the session stamp `+0x571EC`. A native `SAVS` file whose body is not the
port's record therefore fails by name instead of being decoded as a guess
(`srpg_save_native_body_is_refused_by_name`). The manager surface itself no
longer refuses: the twelve file/interruption members, the save/load round trip,
`interruption.sav`, the atomic commit and the corrupt-file refusal are pinned
by the `src/save.rs` tests, and the `ScriptCall_Save` dispatch by the hook
table.

| Date | Change | Remaining scope |
| --- | --- | --- |
| 2026-12-09 | Recovered the manager object, the fourteen-member dispatch, the shared writer/reader pair, the 0x28-byte header and the `setTemporaryInterruptionData` checkpoint, so the BATTLESETUP stop is classified as the save format rather than a member gap; nothing was implemented. | The stream body (list records, the 0x190 table, four cells, the stamp) and the restart switch's ini key. |
| 2026-12-09 | Implemented `src/save.rs` and answered `setTemporaryInterruptionData`: the ini restart switch (this copy: zero key, native no-op), the savable-scene gate, the 0x28 header (magic/fingerprint/stamp/version) with the reader's own gates, the 0x0C body prefix (map id, step, elapsed time) and the interruption session cells; the twelve file members keep named refusals with their handler's first missing service. The BATTLESETUP stop advanced past the manager to `game session does not declare "getMapCommonEventList"`. | The file envelope (`save%02d.sav` writer/reader, the folder scan), the body layers past `+0x0C` (five session words, uneval custom text, the 0x190 table, four list groups, `0x4966D0`), the project fingerprint (`SATD-srpgstudio-project-fields`) and a wall-clock stamp source. |
| 2026-12-12 | Closed: the fourteen members answer over the client's Save mount with the native header and the port's `PSV1` record; `ScriptCall_Save(path)` dispatches before each write; the round trip, `interruption.sav`, the atomic commit and the corrupt-file refusal are pinned by `src/save.rs` tests. | The native body layers (`0x4966D0`, the 0x190 table, the four cells) stay unread; native streams are refused by name. |

## Dangling ids adjudicated in the ledger (2026-12-15)

`open-ledger.tsv` also adjudicates the ids that code or the native-api reference
names without a register entry above: `SATD-srpgstudio-class-list`,
`SATD-srpgstudio-class-custom`, `SATD-srpgstudio-sound-table`,
`SATD-srpgstudio-unit-chip`, `SATD-srpgstudio-map-scene`,
`SATD-srpgstudio-material-voice`, `SATD-srpgstudio-user-data`,
`SATD-srpgstudio-unit-custom`, `SATD-srpgstudio-skill-reference-list`,
`SATD-srpgstudio-battle-setup`, `SATD-srpgstudio-map-info`,
`SATD-srpgstudio-map-list` and `SATD-srpgstudio-title-surface`. The named
refusal paths in code stay in place.
