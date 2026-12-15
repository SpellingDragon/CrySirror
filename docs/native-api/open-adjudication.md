# Canonical Open Adjudication Vocabulary

[All engines](README.md)

This document defines the single-layer canonical adjudication vocabulary for
`crates/crysirror-<engine>/open-ledger.tsv` and the M2 zero-unadjudicated-open
gate (`skills/pc2android/scripts/open_census.py`).

## 1. Source status vs. terminal adjudication category

`docs/native-api/README.md` (`## Status`) records **source-level** dispatch
and probe labels (`Handled`, `Partial`, `Unsupported`, `Original no-op`,
`Empty handler`, `Decode only`, `Unreviewed`, `Open`, `Continuation`,
`Parameterized`, `Guard / allowlist`, `Return only`). Those labels describe
what a Rust source branch or native probe currently states.

In `open-ledger.tsv`, source labels and final gate verdicts are separated into
five tab-separated columns (`id`, `surface`, `native_status`, `category`,
`evidence`):

- `native_status` records the upstream or adapter source label from code or
  inventories (for example `Open`, `Recorded`, `Unsupported`, `Handled`).
- `category` records the **terminal adjudication verdict**. Only the five
  canonical slugs below are valid terminal categories.

**`Open` is never a terminal adjudication category (`Open` 绝非终态).**
`Open` (and its captured variant `Status::Recorded`, which publishes as `Open`)
denotes an unadjudicated input status only. Leaving a row as `open`, `Open`,
`partial`, `deferred`, or bypassing it via `tier_exempt` is forbidden (`禁止`)
and rejected by `open_census.py`.

## 2. Five canonical terminal categories (`CATEGORIES`)

Every row in `crates/crysirror-<engine>/open-ledger.tsv` must resolve to
exactly one of these five canonical slugs (`open_census.CATEGORIES`):

| Canonical slug | Chinese term | Terminal meaning | Required evidence |
| --- | --- | --- | --- |
| `implemented` | 已实现 | Executable, tested implementation exists in the engine crate or shared CrySirror service | Source file/symbol and test anchor proving real execution semantics |
| `unsupported` | Unsupported | Deliberate policy, platform, or ADR-adjudicated refusal that fails visibly by name | Named refusal site (`Error::Unsupported` / `Route::Unsupported`), policy class, and rationale or SATD key |
| `host-substitute` | 宿主替代 | Native OS/window/GPU/audio/input/text facility replaced equivalently by CrySirror host services | Exact shared service boundary (`crysirror-core::HostServices`, `crysirror-wgpu`, `crysirror-text`, `crysirror-audio`, `InputFrame`, `ClientStorage`, etc.) |
| `unreachable` | 静态不可达 | Entry exists in native export/type/dispatch tables, but static census proves zero reachable game call sites or complete shadowing | Concrete static proof (callsite census count, PE export vs. reached-handler diff, type-library vs. script call diff, unused-opcode scan, or documented shadowing site) |
| `preprocess-substitute` | 资源预处理替代 | Non-whitelist game asset format transcoded at `pc2android` packaging time so the engine needs no single-game decoder | Real converter binding in `transcode_aoi_iv50_movies` or `resource_preprocess.py` (`AUDIO_CONVERSIONS` / `IMAGE_CONVERSIONS`) plus format proof |

### 2.1 `implemented` — 已实现

- **Definition**: The native call, opcode, or behaviour group has an actual
  executable semantic path in the engine crate or shared service, without
  inventing guest results or silently dropping inputs.
- **Evidence requirement (证据要求)**: `evidence` must point to concrete
  source symbols and verification tests (for example
  `crates/crysirror-<engine>/src/...` and `crates/<crate>/tests/...`).
- **Counter-examples (反例 — 禁止归入 `implemented`)**:
  - Capture-only stubs (`Status::Recorded`) that log an invocation and advance
    the instruction pointer without executing real semantics.
  - Fabricated default return values or silent fallbacks invented to keep a
    script moving past an unrecovered structure.

### 2.2 `unsupported` — Unsupported（政策或平台边界具名拒绝）

- **Definition**: Deliberate, named refusal enforced because the native surface
  crosses an excluded platform/OS boundary, external process/network/device
  surface, unsupported middleware/shader pipeline, or an ADR-ratified boundary
  refusal (including `SATD-bishop-snapshot`).
- **Evidence requirement (证据要求)**: `evidence` must cite the named refusal
  path (`Error::Unsupported(...)` or `Route::Unsupported("...")`), its policy
  rationale or fixed whitelist entry (such as an Artemis `host_map.rs`
  `Route::Unsupported` entry classified by `UnsupportedPolicy`, or a
  registered `SATD` key), and confirm no network/process/platform side effect
  occurs.
- **Counter-examples (反例 — 禁止归入 `unsupported`)**:
  - Uninvestigated or unfinished TODOs labelled `unsupported` without a policy
    or architectural rationale (`禁止`以未调查清楚为由冒充 `unsupported`).
  - Asset decoding gaps solvable by `pc2android` packaging conversion (must be
    `preprocess-substitute`, not `unsupported`).
  - Entries absent from a game's script call sites without a policy refusal
    (must carry static proof and use `unreachable`).
  - Capabilities already replaced by shared CrySirror host services (must use
    `host-substitute`).

### 2.3 `host-substitute` — 宿主替代

- **Definition**: Native platform infrastructure (Win32 window creation, timers,
  cursor/keyboard polling, D3D9/D3D11 device setup, Direct2D/DirectWrite font
  factories, DirectSound/WINMM output, raw desktop file dialogs) is
  deliberately not re-implemented per engine because CrySirror's shared host
  capabilities (`crysirror-core::HostServices`, `crysirror-wgpu`,
  `crysirror-shaders`, `crysirror-text`, `crysirror-audio`, `crysirror-image`,
  `InputFrame`, `ClientStorage`) perform the equivalent role for every engine.
- **Evidence requirement (证据要求)**: `evidence` must name the specific
  CrySirror shared crate or `HostServices` capability and adapter integration
  boundary that substitutes for the native component.
- **Counter-examples (反例 — 禁止归入 `host-substitute`)**:
  - Claiming `host-substitute` when neither the adapter nor any shared host
    service actually supplies the capability.
  - Build-time asset transcoding/format adaptation handled before launch by
    `pc2android` (must use `preprocess-substitute`).
  - Excluded OS/device actions with no host equivalent (such as clipboard
    write, shell execution, or device vibration — must use `unsupported`).

### 2.4 `unreachable` — 静态不可达

- **Definition**: A native export, type-library member, opcode definition, or
  binary/framework entry exists in static metadata, yet static analysis of the
  target profile's executable and scripts demonstrates zero reachable runtime
  call sites (or unconditional shadowing prior to dispatch).
- **Evidence requirement (证据要求)**: `evidence` must carry reproducible static
  proof, such as callsite census counts (`callsite-census`), PE export vs.
  handler reachability sets (e.g., 135 unreached of 198 `AGS.dll` exports),
  type library vs. script call diffs (e.g., 33 uncalled `IRootItem` members
  of `DENOMINATOR = 131`), unused opcode scans (e.g., Aoi `0x63`/`0x64`/`0x65`
  defined but unused by this game in `crates/crysirror-aoi/SATD.md`), or an
  explicit static shadowing site (e.g., Artemis `goto` shadowed by the
  framework's own `tags.goto` in `host_map.rs`).
- **Counter-examples (反例 — 禁止归入 `unreachable`)**:
  - Unverified guesses ("probably unused") with no static census or scan
    evidence (`禁止`无静态证据的 `unreachable` 归类).
  - Asset format gaps solvable via `pc2android` preprocessing (ADR-2 rejects
    marking convertible resources as `unreachable`; they must use
    `preprocess-substitute`).
  - Gameplay, menu, scene, or audio paths known to execute in target runs
    that fail because semantics are still missing.

### 2.5 `preprocess-substitute` — 资源预处理替代

- **Definition**: A game ships assets in an unwhitelisted or legacy format that
  is deterministically converted during `pc2android` staging/build packaging
  into a CrySirror-supported format using a mature open-source tool (`ffmpeg`),
  so engine crates never accumulate one-title decoders (`ADR-2`).
- **Evidence requirement (证据要求)**: `evidence` must bind to a **real,
  existing** conversion rule in `pc2android`:
  1. `transcode_aoi_iv50_movies` in `skills/pc2android/scripts/pc2android.py`
     (transcodes Aoi/AGS loose Indeo 5 `.avi` files via `ffmpeg`
     `libtheora`/`libvorbis` to `<stem>.ogv`, consumed by `crysirror-aoi`
     `0xe1` through `HostServices::media_*`; raw un-staged IV50 AVI fails by
     name); or
  2. `preprocess_assets` in `skills/pc2android/scripts/resource_preprocess.py`
     (in-place `ffmpeg` conversion keeping relative path and filename:
     `AUDIO_CONVERSIONS` `{aif, aiff, wma, ape, m4a, aac, au, caf}` -> `.flac`,
     `IMAGE_CONVERSIONS` `{avif, jxl}` -> `.png`; CrySirror recognizes the
     converted targets by content in `crates/crysirror-image/src/formats.rs`
     and through the audio codec features in `crates/crysirror-audio/Cargo.toml`).
- **Counter-examples (反例 — 禁止归入 `preprocess-substitute`)**:
  - Citing an imaginary converter or unbacked rule (such as
    `nonexistent_magic_converter`) — rejected by gate checks.
  - Formats with no target whitelist in CrySirror (e.g., video formats logged
    as `no-whitelist-target` in `resource_preprocess.py` without conversion).
  - VM control flow, opcode semantics, or state-machine gaps that cannot be
    resolved by asset format conversion.

## 3. Distinguishing the four non-`implemented` categories

| Distinction axis | `unsupported` | `host-substitute` | `unreachable` | `preprocess-substitute` |
| --- | --- | --- | --- | --- |
| Primary reason | Policy / platform boundary refusal | Replaced by CrySirror shared host service | Zero reachable call sites in target scripts/profile | Non-whitelisted asset converted in `pc2android` build stage |
| Runtime behaviour if reached | Fails visibly by name (`Error::Unsupported` / `Route::Unsupported`), no side effect | Served via shared service (`HostServices`, `wgpu`, `text`, `audio`, `InputFrame`, `ClientStorage`) | Never reached in target corpus (or shadowed before entry) | Engine consumes converted whitelisted format (`media_*`, `crysirror-image`, `crysirror-audio`); raw un-staged file fails by name |
| Required proof | Policy rationale + whitelist/refusal site or SATD key | Named shared service & adapter integration site | Callsite census / static cross-table count / shadowing site | Real `transcode_aoi_iv50_movies` or `resource_preprocess` conversion rule |
| Forbidden misuse (反例) | Labelling uninvestigated gaps or convertible assets as `unsupported` | Claiming substitution with no shared host service backing | Guessing "unused" without census proof, or hiding convertible assets | Inventing nonexistent converters or applying to VM logic |

## 4. Ledger schema and prohibited mixed status terms

`skills/pc2android/scripts/open_census.py` (`load_ledger`, `scan_engine`,
`unadjudicated`) enforces a single-layer rule with zero exemptions:

- **Path**: `crates/crysirror-<engine>/open-ledger.tsv`
- **Columns (`LEDGER_COLUMNS`)**: `id`, `surface`, `native_status`, `category`,
  `evidence` (tab-separated).
- **Mandatory invariants**:
  - `id`, `surface`, `native_status`, and `evidence` must all be non-empty.
  - `category` must match one of the five canonical lowercase slugs in
    `CANONICAL_CATEGORIES`.
  - Any `tier_exempt` / `tier-exempt` token in `native_status`, any mixed term
    in `category`, or any `tier_exempt*` file directly under the repository
    root or anywhere under the engine crate directory is rejected immediately
    (`errors` and `unadjudicated > 0`; `load_ledger` raises `ValueError` on
    malformed rows).

### Prohibited terms in `category` (反例清单)

The following status words are **forbidden** (`禁止`) in `category` and must
never be treated as terminal verdicts:

- `open` / `Open` (source-level unadjudicated marker only, never a terminal category)
- `partial` / `Partial` (mixed incomplete state forbidden in M2 ledgers)
- `deferred` (unadjudicated deferral forbidden)
- `tier_exempt` / `tier-exempt` (M2 tiered exemption abolished)
- `recorded` / `Recorded` / `unreviewed` / `Handled` / `wontfix` (source/legacy labels or non-canonical tokens; never valid `category` values)

## 5. Special ADR rulings

### `SATD-bishop-snapshot` (Shared Lua VM snapshot refusal -> `unsupported`)

- **Ruling**: Adjudicated as **`unsupported`** (deliberate boundary refusal),
  never left as an unadjudicated `Open` gap or pending `implemented` work.
- **Provenance**:
  - `BishopVm::snapshot` and `BishopVm::restore`
    (`crates/crysirror-bishop/src/adapter.rs`) explicitly return
    `Error::Unsupported(... SATD-bishop-snapshot ...)`.
  - `crates/crysirror-bishop/SATD.md` (`## SATD-bishop-snapshot — no state
    serialisation`) documents the structural reason: shared
    `crysirror_lua::Lua` exposes no arena state serialisation (tables,
    functions, cells, threads, the global table), and a snapshot omitting
    script state would silently lose the game; in-game saves instead use the
    rewritten session store (`crate::save::SessionSnapshot`).
  - Per M2 ADR-3, `crysirror-lua` does **not** add whole-VM state
    serialisation; the named refusal stays in place and is recorded in
    `crates/crysirror-bishop/open-ledger.tsv` with `category = unsupported`.
  - (By comparison, `crates/crysirror-artemis/src/snapshot.rs` serialises the
    native non-Lua engine state — script stack frames by source and cursor,
    native variable table, layer tree, tag/flag records — while explicitly
    excluding `Machine::lua`; `Machine::snapshot_bytes` / `session_snapshot` in
    `crates/crysirror-artemis/src/vm.rs` refuse by name while a host worker
    ticket (audio/font/image preparation, civil-clock query) is live, likewise
    requiring no `crysirror-lua` heap serialisation.)

## 6. Engine ledger & evidence index

Every target CrySirror engine's authoritative M2 ledger and its source/doc
provenance live at the paths below:

| Engine | Ledger (`open-ledger.tsv`) | Source inventory & SATD provenance | Native API doc |
| --- | --- | --- | --- |
| `aoi` | `crates/crysirror-aoi/open-ledger.tsv` | `crates/crysirror-aoi/src/syscalls.rs` (`INVENTORY`, `Status::{Handled, Recorded, Open, OriginalNoop}`), `crates/crysirror-aoi/src/vm.rs` (opcodes `0x63`/`0x64`/`0x65` defined but unused by this game), `crates/crysirror-aoi/SATD.md`, `crates/crysirror-aoi/README.md` | `docs/native-api/aoi.md` |
| `pasture` | `crates/crysirror-pasture/open-ledger.tsv` | `crates/crysirror-pasture/src/rules.rs` (`BEHAVIOURS`), `crates/crysirror-pasture/SATD.md`, `crates/crysirror-pasture/README.md` | `docs/native-api/pasture.md` |
| `srpgstudio` | `crates/crysirror-srpgstudio/open-ledger.tsv` | `crates/crysirror-srpgstudio/src/host_api.rs` (`ROOT_MEMBERS`, `DENOMINATOR`, `SATD_DENOMINATOR`, `HOOKS`, `Status`), `crates/crysirror-srpgstudio/SATD.md`, `crates/crysirror-srpgstudio/README.md` | `docs/native-api/srpgstudio.md` |
| `artemis` | `crates/crysirror-artemis/open-ledger.tsv` | `crates/crysirror-artemis/src/host_map.rs` (`NATIVE_TAGS`, `EXTRA_TAGS`, `CLUA_METHODS`, `OFF_TABLE_METHODS`, `Route`, `State`), `crates/crysirror-artemis/SATD.md`, `crates/crysirror-artemis/README.md` | `docs/native-api/artemis.md` |
| `bishop` | `crates/crysirror-bishop/open-ledger.tsv` | `crates/crysirror-bishop/src/system.rs` (`API`, `SUBSET`, `call_native`), `crates/crysirror-bishop/src/adapter.rs` (`SATD-bishop-snapshot`), `crates/crysirror-bishop/SATD.md`, `crates/crysirror-bishop/README.md` | `docs/native-api/bishop.md` |
| `willplus` | `crates/crysirror-willplus/open-ledger.tsv` | `crates/crysirror-willplus/src/tables.rs`, `crates/crysirror-willplus/src/vm.rs`, `crates/crysirror-willplus/src/system.rs`, `crates/crysirror-willplus/README.md` | `docs/native-api/willplus.md` |

Cross-repo tooling and gate consumers:

- Inventory generator & drift check: `tools/native_api_inventory.py` (`TITLES`,
  `--check`) and `docs/native-api/README.md`
- Universal single-layer census scanner (`game-pc2and`):
  `skills/pc2android/scripts/open_census.py`
- Packaging asset preprocessors (`game-pc2and`):
  `skills/pc2android/scripts/resource_preprocess.py` (`preprocess_assets`) and
  `skills/pc2android/scripts/pc2android.py` (`transcode_aoi_iv50_movies`,
  `stage_crysirror_game`, `evaluate_delivery_steps_zero_open`)

## 7. Test-asserted entries (game-pc2and)

The `game-pc2and` gate tests read this document through `CRYSIRROR_SOURCE`
and assert the following entries:

- `tests/test_open_census_vocab.py::TestOpenCensusVocab.test_vocabulary_docs_match_canonical_categories`:
  this document exists, contains every canonical slug and Chinese term,
  contains counter-example wording (反例/禁止), and anchors the engine ledger
  paths above; `open_census.CATEGORIES` equals the five slugs in order.
- `tests/test_open_census_vocab.py::TestOpenCensusVocab.test_vocabulary_rejects_mixed_terms`:
  ledgers carrying `partial`, `deferred`, `open`, or `tier_exempt` in
  `category` are rejected by `open_census.scan_engine` / `unadjudicated`.
- `tests/test_open_census_snapshot.py::TestOpenCensusSnapshot.test_shared_snapshot_debts_adjudicated`:
  this document contains the `SATD-bishop-snapshot` ruling, and the Bishop
  ledger records `SATD-bishop-snapshot` with `category = unsupported`.
