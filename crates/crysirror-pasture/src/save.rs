// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! CrySirror snapshots and the original save files.
//!
//! Native state lives in two BSS blobs: `system\system.dat` (1,044 B, read at
//! `0x40f1b`, written at 25 sites) and `system\save.dat` (`fread(..., 0xFDF8,
//! ...)` @ `0x40f56`, 65,016 B, written at `0x30ae6`/`0x310b1`). The 65,016
//! bytes are 21 records of `0xC18` bytes at base VA `0xc4beca8`
//! (`0xFDF8 = 21 x 0xC18`): the save path copies the live state block at
//! `0xc4bc318` over the selected record (`imul ...,0xC18` @ `0x30ab0`,
//! `rep movsd` @ `0x30ac9`) and dumps the whole array; a load copies a record
//! back over the live block (`0x85bc`–`0x85d7`).
//!
//! A record has no header, version or per-record tag. All byte spans across
//! the `0xC18`-byte record and each `0xA0`-byte patient entry are fixed by the
//! profile binary and listed in [`SLOT_SPANS`] and [`RECORD_SPANS`]: scalar
//! resources and phases (`+0x000..+0x038`), the 15-entry research/skill table
//! (`+0x038..+0x078`), UI/network/examination/outing flags (`+0x088..+0x0FC`),
//! the 10 live-feed entries (`+0x0FC..+0x174`), the 8 ward-room records
//! (`+0x174..+0x2F4`), the 13 patient records (`+0x2F4..+0xB14`) mapped directly
//! into [`GameState`], and the person/item-box/commission tables
//! (`+0xB14..+0xC18`). Bidirectional [`OriginalSaveDat`] <-> [`GameState`]
//! conversion preserves every non-[`GameState`] byte and every other slot
//! verbatim.
//!
//! The port's own state stays a versioned snapshot in the client's Save
//! namespace. An imported original `save.dat` is one byte-preserving image in
//! the same namespace; the installation directory is never a destination.
//!
//! [`GameState`]: crate::rules::GameState

use crate::{
    data::{self, SystemTable},
    rules::{GameState, PORT_BYTES, RecordBlock, RecordHook},
};
use anyhow::{Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
    state::ClientId,
};
use std::ops::Range;

/// Snapshot magic; a foreign or truncated blob fails before any parse.
pub const SNAPSHOT_MAGIC: [u8; 8] = *b"PRISONSV";
/// Snapshot layout version carried in every blob (`Machine::snapshot_schema`).
pub const SNAPSHOT_SCHEMA: u32 = 1;
/// Magic, schema and the port-section length.
const HEADER_BYTES: usize = 16;

/// Bytes of one native save record (`imul ...,0xC18` @ `0x30ab0`, `0x30b64`;
/// `rep movsd` of `0x306` dwords over the live block @ `0x30ac9`).
pub const SLOT_BLOCK_BYTES: usize = 0xC18;
/// Records in an original `save.dat`: `0xFDF8 = 21 x 0xC18` @ `0x40f56`.
pub const SAVE_DAT_SLOTS: usize = 21;
/// Native `save.dat` read size (`0xFDF8` @ `0x40f56`).
pub const SAVE_DAT_BYTES: usize = SLOT_BLOCK_BYTES * SAVE_DAT_SLOTS;
/// Base VA of the 21-record array (`fread` destination @ `0x40f51`).
pub const SAVE_DAT_BASE_VA: u32 = 0x00C4_BECA8;
/// Live state block copied into a record (`rep movsd` @ `0x30ac9`); a load
/// copies the record back over it (`0x85bc`–`0x85d7`).
pub const STATE_BLOCK_VA: u32 = 0x00C4_BC318;
/// File name of the imported original image in the client's Save namespace.
///
/// The `prison_` prefix is the title archive's namespace (`text::TITLE_PROFILE`),
/// not the engine id: an installed save belongs to that archive and must keep
/// loading by the same name.
pub const ORIGINAL_SAVE_FILE: &str = "prison_save_dat.orig";

/// Research funds inside one record (`0xc4bc318`: clamped `0..=999_999_999`
/// @ `0x407b66`..`0x407b88`, rendered @ `0x424ffa`).
pub const SLOT_FUNDS_OFFSET: usize = 0x000;
/// Scene / time-slot stage (`0xc4bc31c`: `0..=5` @ `0x408377`, `0x42b35d`,
/// `0x42dbc7`).
pub const SLOT_STAGE_OFFSET: usize = 0x004;
/// Day word inside one record (`0xc4bc320`: `mov`/`inc`/`mov` at
/// `0x27b1b`–`0x27b21`, `cmp 0x3c` at `0x27b26`).
pub const SLOT_DAY_OFFSET: usize = 0x008;
/// Day period / action-slot counter inside one record (`0xc4bc324`: cleared @
/// `0x427b36`, `cmp 6` gate @ `0x4294ed`; mapped to `GameState::week`).
pub const SLOT_WEEK_OFFSET: usize = 0x00C;
/// Facility security gauge (`0xc4bc328`: clamped `0..=100` @ `0x407e3e`,
/// alert icons @ `0x429210`, game over `<= 0` @ `0x42705d`).
pub const SLOT_SECURITY_OFFSET: usize = 0x010;
/// Reserved unused dword between security and outbreak (`0xc4bc32c`: 0 `.text`
/// references in profile binary).
pub const SLOT_RESERVED_014_OFFSET: usize = 0x014;
/// Outbreak progress percentage (`0xc4bc330`: clamped `0..=100` @ `0x407e7b`,
/// rendered @ `0x42349b`, game over `>= 100` @ `0x426f1d`).
pub const SLOT_OUTBREAK_OFFSET: usize = 0x018;
/// Outing facility story stage flag (`0xc4bc334`: set day 41 @ `0x41437d`,
/// branched @ `0x409e65`).
pub const SLOT_OUTING_STORY_OFFSET: usize = 0x01C;
/// Prologue / intro active flag (`0xc4bc338`: set 1 @ `0x4082be`, cleared @
/// `0x4084bc`, HUD gate @ `0x40d159`).
pub const SLOT_PROLOGUE_OFFSET: usize = 0x020;
/// Examination assistant mode toggle (`0xc4bc33c`: toggled `0/1` @ `0x429cee`,
/// sprite `0x38 + v` @ `0x418c72`, roll branch @ `0x40b9b8`).
pub const SLOT_EXAM_TOGGLE_OFFSET: usize = 0x024;
/// Day phase word (`0xc4bc340`: `0..=3` and `0xB` panel state @ `0x4084da`,
/// `0x427d8a`, `0x42ae09`).
pub const SLOT_DAY_PHASE_OFFSET: usize = 0x028;
/// Saved day-phase backup across modal `0xB` panels (`0xc4bc344`: saved/restored
/// @ `0x422edf`..`0x422efb`, `0x427d9d`).
pub const SLOT_SAVED_PHASE_OFFSET: usize = 0x02C;
/// Mid-game story/case unlock flag (`0xc4bc348`: set 1 @ `0x4174a7`, checked @
/// `0x40c960`, `0x428fbf`).
pub const SLOT_STORY_UNLOCK_OFFSET: usize = 0x030;
/// Research points (`0xc4bc34c`: clamped `>= 0` @ `0x407e24`, spent in skills
/// UI @ `0x41f6c2`..`0x41f72a`).
pub const SLOT_RESEARCH_POINTS_OFFSET: usize = 0x034;
/// 1-based prerequisite array sentinel (`0xc4bc350`: indexed
/// `[prereq * 4 + 0xc4bc350]` @ `0x41f6af`, `0x4202ea`).
pub const SLOT_SKILL_SENTINEL_OFFSET: usize = 0x038;
/// 15 research/skill flags (`0xc4bc354..0xc4bc390`; indices 0..8 and 10..14
/// active, index 9 skipped @ `0x41f610`, `0x41fef7`).
pub const SLOT_SKILLS_OFFSET: usize = 0x03C;
/// Number of skill dwords at [`SLOT_SKILLS_OFFSET`].
pub const SLOT_SKILL_COUNT: usize = 15;
/// Reserved unused gap between skill table and command-bar alert flags
/// (`0xc4bc390..0xc4bc3a0`: 0 `.text` references in profile binary).
pub const SLOT_RESERVED_078_OFFSET: usize = 0x078;
/// Bytes of the unused gap at [`SLOT_RESERVED_078_OFFSET`].
pub const SLOT_RESERVED_078_BYTES: usize = 16;
/// 6 command-bar alert badge flags (`0xc4bc3a0..0xc4bc3b8`: cleared @
/// `0x42a194`, rendered @ `0x42c2ea`).
pub const SLOT_COMMAND_ALERTS_OFFSET: usize = 0x088;
/// Number of command-bar slots at [`SLOT_COMMAND_ALERTS_OFFSET`].
pub const SLOT_COMMAND_ALERT_COUNT: usize = 6;
/// 5 network-hub alert badge flags (`0xc4bc3b8..0xc4bc3cc` @ `0x4196cb`,
/// `0x42c2fd`).
pub const SLOT_NETWORK_ALERTS_OFFSET: usize = 0x0A0;
/// 5 network-hub slot unlock flags (`0xc4bc3cc..0xc4bc3e0` @ `0x418dd1`,
/// `0x428b57`, `0x41f81b`).
pub const SLOT_NETWORK_UNLOCKS_OFFSET: usize = 0x0B4;
/// Number of network-hub slots at [`SLOT_NETWORK_ALERTS_OFFSET`].
pub const SLOT_NETWORK_SLOT_COUNT: usize = 5;
/// 4 examination item/tool unlock flags (`0xc4bc3e0..0xc4bc3f0` @ `0x40c210`,
/// `0x40ea90`, capacity @ `0x40840b`).
pub const SLOT_EXAM_ITEMS_OFFSET: usize = 0x0C8;
/// Number of examination item unlock flags at [`SLOT_EXAM_ITEMS_OFFSET`].
pub const SLOT_EXAM_ITEM_COUNT: usize = 4;
/// 4 outing destination unlock flags (`0xc4bc3f0..0xc4bc400`: `movups` clear @
/// `0x414321`, indexed @ `0x414153`).
pub const SLOT_OUTING_DESTS_OFFSET: usize = 0x0D8;
/// Number of outing destination slots at [`SLOT_OUTING_DESTS_OFFSET`].
pub const SLOT_OUTING_DEST_COUNT: usize = 4;
/// Outing master availability flag (`0xc4bc400`: cleared @ `0x427b57`, set @
/// `0x414315`, `0x428b89`).
pub const SLOT_OUTING_ENABLED_OFFSET: usize = 0x0E8;
/// 4 event and tutorial one-shot flags (`0xc4bc404..0xc4bc414`: day-37/jump/
/// ward/outing @ `0x4274c8`, `0x409575`, `0x4463c1`, `0x44734c`).
pub const SLOT_EVENT_FLAGS_OFFSET: usize = 0x0EC;
/// Number of event/tutorial flags at [`SLOT_EVENT_FLAGS_OFFSET`].
pub const SLOT_EVENT_FLAG_COUNT: usize = 4;
/// 10 live-feed entries (`0xc4bc414..0xc4bc48c`: 10 x 12 B `[kind, unread,
/// watched]` @ `0x407525`, `0x4163b0`..`0x416807`).
pub const SLOT_LIVE_RECORDS_OFFSET: usize = 0x0FC;
/// Number of live-feed entries at [`SLOT_LIVE_RECORDS_OFFSET`].
pub const SLOT_LIVE_RECORD_COUNT: usize = 10;
/// Bytes per live-feed entry (`3 x 4` B).
pub const LIVE_RECORD_BYTES: usize = 12;
/// 8 ward/quarantine room records (`0xc4bc48c..0xc4bc60c`: 8 x `0x30` B cleared
/// @ `0x40755a`..`0x407593`, active rooms `1..=6` @ `0x4251a0`, `0x429194`).
pub const SLOT_ROOMS_OFFSET: usize = 0x174;
/// Number of ward-room entries at [`SLOT_ROOMS_OFFSET`].
pub const SLOT_ROOM_COUNT: usize = 8;
/// Bytes per ward-room entry (`0x30`).
pub const WARD_ROOM_BYTES: usize = 0x30;
/// 32-bit state words in a ward-room entry (`8` intermediate dwords between
/// `[occupied, patient_index]` and `[button_state, status]`).
pub const WARD_ROOM_STATE_WORDS: usize = 8;
/// First patient record inside one save record (`0xc4bc60c`: the pass pointer
/// is `0xc4bc65c`, `0x50` into the structure, at `0x27c4b`).
pub const SLOT_RECORDS_OFFSET: usize = 0x2F4;
/// Bytes of the 13-record block (`13 x 0xA0`; `0x27ce8`).
pub const SLOT_RECORDS_BYTES: usize = 0x820;
/// Bytes per patient record (`add esi, 0xA0` at `0x27ce8`).
pub const RECORD_BYTES: usize = 0xA0;
/// 13 person-pool listed flags (`0xc4bce2c..0xc4bce60`: initialized `0..3 = 1`,
/// `4..12 = 0` @ `0x407541`..`0x407557`).
pub const SLOT_PERSONS_OFFSET: usize = 0xB14;
/// Number of person-pool flags at [`SLOT_PERSONS_OFFSET`].
pub const SLOT_PERSON_COUNT: usize = 13;
/// 12 item-box cells (`0xc4bce60..0xc4bcef0`: 12 x 12 B `[id, count, occupied]`
/// @ `0x407595`..`0x4075e4`, shop @ `0x41b803`, items @ `0x415e30`).
pub const SLOT_ITEM_BOX_OFFSET: usize = 0xB48;
/// Number of item-box cells at [`SLOT_ITEM_BOX_OFFSET`].
pub const SLOT_ITEM_BOX_COUNT: usize = 12;
/// Bytes per item-box cell (`3 x 4` B).
pub const ITEM_BOX_CELL_BYTES: usize = 12;
/// 4 active commission rows (`0xc4bcef0..0xc4bcf30`: 4 x 16 B `[id, deadline,
/// fee, segment]` @ `0x41a2f0`, `0x426e21`, `0x4087c4`).
pub const SLOT_COMMISSIONS_OFFSET: usize = 0xBD8;
/// Number of commission rows at [`SLOT_COMMISSIONS_OFFSET`].
pub const SLOT_COMMISSION_COUNT: usize = 4;
/// Bytes per commission row (`4 x 4` B).
pub const COMMISSION_ROW_BYTES: usize = 16;

/// Version of the snapshot layout this crate writes.
pub const fn snapshot_schema() -> u32 {
    SNAPSHOT_SCHEMA
}

/// One statically delimited span of a native save record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotSpan {
    /// Offset from the start of the `0xC18` record.
    pub start: usize,
    /// End offset (exclusive).
    pub end: usize,
    /// Statically verified field name and binary evidence (base VA/RVAs).
    pub name: &'static str,
    /// `true` when `name` states a meaning fixed by the profile binary.
    pub established: bool,
}

/// Every byte of one `0xC18` save record, in order.
pub const SLOT_SPANS: [SlotSpan; 30] = [
    SlotSpan {
        start: SLOT_FUNDS_OFFSET,
        end: SLOT_STAGE_OFFSET,
        name: "research funds (0xc4bc318: clamped 0..=999999999 @ 0x407b66..0x407b88, HUD @ 0x424ffa)",
        established: true,
    },
    SlotSpan {
        start: SLOT_STAGE_OFFSET,
        end: SLOT_DAY_OFFSET,
        name: "scene/time-slot stage (0xc4bc31c: 0..=5 across scene/UI dispatch @ 0x408377, 0x42b35d, 0x42dbc7)",
        established: true,
    },
    SlotSpan {
        start: SLOT_DAY_OFFSET,
        end: SLOT_WEEK_OFFSET,
        name: "day counter (0xc4bc320: mov/inc/mov @ 0x27b1b..0x27b21, cmp 0x3c @ 0x27b26)",
        established: true,
    },
    SlotSpan {
        start: SLOT_WEEK_OFFSET,
        end: SLOT_SECURITY_OFFSET,
        name: "day period / action-slot counter (0xc4bc324: cleared @ 0x427b36, gate 6 @ 0x4294ed; GameState::week)",
        established: true,
    },
    SlotSpan {
        start: SLOT_SECURITY_OFFSET,
        end: SLOT_RESERVED_014_OFFSET,
        name: "facility security gauge (0xc4bc328: clamped 0..=100 @ 0x407e3e, alert icons @ 0x429210, game over <=0 @ 0x42705d)",
        established: true,
    },
    SlotSpan {
        start: SLOT_RESERVED_014_OFFSET,
        end: SLOT_OUTBREAK_OFFSET,
        name: "reserved unused dword between security and outbreak (0xc4bc32c: zero .text references, preserved verbatim)",
        established: true,
    },
    SlotSpan {
        start: SLOT_OUTBREAK_OFFSET,
        end: SLOT_OUTING_STORY_OFFSET,
        name: "outbreak progress percentage (0xc4bc330: clamped 0..=100 @ 0x407e7b, HUD @ 0x42349b, game over >=100 @ 0x426f1d)",
        established: true,
    },
    SlotSpan {
        start: SLOT_OUTING_STORY_OFFSET,
        end: SLOT_PROLOGUE_OFFSET,
        name: "outing facility story stage flag (0xc4bc334: set day 41 @ 0x41437d, branched @ 0x409e65)",
        established: true,
    },
    SlotSpan {
        start: SLOT_PROLOGUE_OFFSET,
        end: SLOT_EXAM_TOGGLE_OFFSET,
        name: "prologue active flag (0xc4bc338: 1 in intro @ 0x4082be, cleared @ 0x4084bc, HUD gate @ 0x40d159)",
        established: true,
    },
    SlotSpan {
        start: SLOT_EXAM_TOGGLE_OFFSET,
        end: SLOT_DAY_PHASE_OFFSET,
        name: "examination assistant mode toggle (0xc4bc33c: toggled 0/1 @ 0x429cee, sprite 0x38+v @ 0x418c72, roll @ 0x40b9b8)",
        established: true,
    },
    SlotSpan {
        start: SLOT_DAY_PHASE_OFFSET,
        end: SLOT_SAVED_PHASE_OFFSET,
        name: "day phase word (0xc4bc340: 0..=3 / 0xb panel state @ 0x4084da, 0x427d8a, 0x42ae09)",
        established: true,
    },
    SlotSpan {
        start: SLOT_SAVED_PHASE_OFFSET,
        end: SLOT_STORY_UNLOCK_OFFSET,
        name: "saved day phase backup (0xc4bc344: saved/restored across panel 0xb @ 0x422edf..0x422efb, 0x427d9d)",
        established: true,
    },
    SlotSpan {
        start: SLOT_STORY_UNLOCK_OFFSET,
        end: SLOT_RESEARCH_POINTS_OFFSET,
        name: "mid-game story/case unlock flag (0xc4bc348: set 1 @ 0x4174a7, checked @ 0x40c960, 0x428fbf)",
        established: true,
    },
    SlotSpan {
        start: SLOT_RESEARCH_POINTS_OFFSET,
        end: SLOT_SKILL_SENTINEL_OFFSET,
        name: "research points (0xc4bc34c: clamped >=0 @ 0x407e24, spent in skills UI @ 0x41f6c2..0x41f72a)",
        established: true,
    },
    SlotSpan {
        start: SLOT_SKILL_SENTINEL_OFFSET,
        end: SLOT_SKILLS_OFFSET,
        name: "1-based skill prerequisite array sentinel (0xc4bc350: indexed [prereq*4+0xc4bc350] @ 0x41f6af, 0x4202ea)",
        established: true,
    },
    SlotSpan {
        start: SLOT_SKILLS_OFFSET,
        end: SLOT_SKILLS_OFFSET + SLOT_SKILL_COUNT * 4,
        name: "15 research/skill learned flags (0xc4bc354..0xc4bc390: 15x4B; idx 0..8 and 10..14 active, idx 9 skipped @ 0x41f610, 0x41f7a5)",
        established: true,
    },
    SlotSpan {
        start: SLOT_RESERVED_078_OFFSET,
        end: SLOT_RESERVED_078_OFFSET + SLOT_RESERVED_078_BYTES,
        name: "reserved unused gap before command-bar badges (0xc4bc390..0xc4bc3a0: zero .text references, preserved verbatim)",
        established: true,
    },
    SlotSpan {
        start: SLOT_COMMAND_ALERTS_OFFSET,
        end: SLOT_COMMAND_ALERTS_OFFSET + SLOT_COMMAND_ALERT_COUNT * 4,
        name: "6 command-bar alert badge flags (0xc4bc3a0..0xc4bc3b8: 6x4B, drawn @ 0x42c2ea, cleared @ 0x42a194)",
        established: true,
    },
    SlotSpan {
        start: SLOT_NETWORK_ALERTS_OFFSET,
        end: SLOT_NETWORK_ALERTS_OFFSET + SLOT_NETWORK_SLOT_COUNT * 4,
        name: "5 network hub alert badge flags (0xc4bc3b8..0xc4bc3cc: 5x4B; live/mail/outing alerts @ 0x4196cb, 0x42c2fd)",
        established: true,
    },
    SlotSpan {
        start: SLOT_NETWORK_UNLOCKS_OFFSET,
        end: SLOT_NETWORK_UNLOCKS_OFFSET + SLOT_NETWORK_SLOT_COUNT * 4,
        name: "5 network hub slot unlock flags (0xc4bc3cc..0xc4bc3e0: 5x4B; grid cap @ 0x418dd1, dark web @ 0x428b57, skill 5 @ 0x41f81b)",
        established: true,
    },
    SlotSpan {
        start: SLOT_EXAM_ITEMS_OFFSET,
        end: SLOT_EXAM_ITEMS_OFFSET + SLOT_EXAM_ITEM_COUNT * 4,
        name: "4 examination tool/item unlock flags (0xc4bc3e0..0xc4bc3f0: 4x4B; indexed @ 0x40c210, 0x40ea90, capacity @ 0x40840b)",
        established: true,
    },
    SlotSpan {
        start: SLOT_OUTING_DESTS_OFFSET,
        end: SLOT_OUTING_DESTS_OFFSET + SLOT_OUTING_DEST_COUNT * 4,
        name: "4 outing destination unlock flags (0xc4bc3f0..0xc4bc400: 4x4B; movups clear @ 0x414321, indexed @ 0x414153)",
        established: true,
    },
    SlotSpan {
        start: SLOT_OUTING_ENABLED_OFFSET,
        end: SLOT_EVENT_FLAGS_OFFSET,
        name: "outing master availability flag (0xc4bc400: cleared @ 0x427b57, set @ 0x414315, 0x428b89)",
        established: true,
    },
    SlotSpan {
        start: SLOT_EVENT_FLAGS_OFFSET,
        end: SLOT_EVENT_FLAGS_OFFSET + SLOT_EVENT_FLAG_COUNT * 4,
        name: "4 event and tutorial one-shot flags (0xc4bc404..0xc4bc414: day-37/jump/ward/outing @ 0x4274c8, 0x409575, 0x4463c1, 0x44734c)",
        established: true,
    },
    SlotSpan {
        start: SLOT_LIVE_RECORDS_OFFSET,
        end: SLOT_LIVE_RECORDS_OFFSET + SLOT_LIVE_RECORD_COUNT * LIVE_RECORD_BYTES,
        name: "10 live-feed stream entries (0xc4bc414..0xc4bc48c: 10x12B [kind, unread, watched] @ 0x407525, 0x4163b0..0x416807)",
        established: true,
    },
    SlotSpan {
        start: SLOT_ROOMS_OFFSET,
        end: SLOT_ROOMS_OFFSET + SLOT_ROOM_COUNT * WARD_ROOM_BYTES,
        name: "8 ward/quarantine room records (0xc4bc48c..0xc4bc60c: 8x0x30B cleared @ 0x40755a..0x407593, active 1..=6 @ 0x4251a0, 0x429194)",
        established: true,
    },
    SlotSpan {
        start: SLOT_RECORDS_OFFSET,
        end: SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES,
        name: "13 patient records (0xc4bc60c..0xc4bce2c, stride 0xa0; 0x27c4b, 0x27ce8; mapped to GameState::records)",
        established: true,
    },
    SlotSpan {
        start: SLOT_PERSONS_OFFSET,
        end: SLOT_PERSONS_OFFSET + SLOT_PERSON_COUNT * 4,
        name: "13 person-pool listed flags (0xc4bce2c..0xc4bce60: 13x4B initialized 0..3=1, 4..12=0 @ 0x407541..0x407557)",
        established: true,
    },
    SlotSpan {
        start: SLOT_ITEM_BOX_OFFSET,
        end: SLOT_ITEM_BOX_OFFSET + SLOT_ITEM_BOX_COUNT * ITEM_BOX_CELL_BYTES,
        name: "12 item-box cells (0xc4bce60..0xc4bcef0: 12x12B [id, count, occupied] @ 0x407595..0x4075e4, shop @ 0x41b803, items @ 0x415e30)",
        established: true,
    },
    SlotSpan {
        start: SLOT_COMMISSIONS_OFFSET,
        end: SLOT_BLOCK_BYTES,
        name: "4 active commission rows (0xc4bcef0..0xc4bcf30: 4x16B [id, deadline, fee, segment] @ 0x41a2f0, 0x426e21, 0x4087c4)",
        established: true,
    },
];

/// Every byte of one `0xA0` patient record, in order.
///
/// The offsets are from the record base (`0xc4bc60c`); the pass pointer sits
/// `0x50` bytes into it (`crate::rules::RECORD_BASE_OFFSET`).
pub const RECORD_SPANS: [SlotSpan; 31] = [
    SlotSpan {
        start: 0x00,
        end: 0x04,
        name: "onset/preset gate (record+0x00 = [esi-0x50]: fixed 1..9 or generated >=10 @ 0x428d37, pass gate @ 0x27c50, outbreak @ 0x47a8e)",
        established: true,
    },
    SlotSpan {
        start: 0x04,
        end: 0x08,
        name: "gender/body variant (record+0x04 = [esi-0x4c]: name selector @ 0x442164, pass cmp 1 @ 0x27c6b)",
        established: true,
    },
    SlotSpan {
        start: 0x08,
        end: 0x0C,
        name: "surname string-table index (record+0x08 = [esi-0x48]: table 0x47b0c4 @ 0x408629, 0x428d62, 0x442152)",
        established: true,
    },
    SlotSpan {
        start: 0x0C,
        end: 0x10,
        name: "given-name string-table index (record+0x0c = [esi-0x44]: table 0x47b0cc @ 0x40863f, 0x428d7f, 0x442143)",
        established: true,
    },
    SlotSpan {
        start: 0x10,
        end: 0x14,
        name: "patient age (record+0x10 = [esi-0x40]: rendered in detail UI @ 0x442234)",
        established: true,
    },
    SlotSpan {
        start: 0x14,
        end: 0x18,
        name: "assigned ward room 0..6 (record+0x14 = [esi-0x3c]: cleared @ 0x4076fe, update gate 6 @ 0x294bf, UI @ 0x441f32)",
        established: true,
    },
    SlotSpan {
        start: 0x18,
        end: 0x1C,
        name: "status/illness kind (record+0x18 = [esi-0x38]: pass cmp 2 @ 0x27c65, update cmp 0 @ 0x294d1, mutator @ 0x407c91)",
        established: true,
    },
    SlotSpan {
        start: 0x1C,
        end: 0x20,
        name: "expression/pose variant (record+0x1c = [esi-0x34]: values 0..4 @ 0x4280fb, pass clear @ 0x27ca1)",
        established: true,
    },
    SlotSpan {
        start: 0x20,
        end: 0x24,
        name: "daily alert flag (record+0x20 = [esi-0x30]: update sets 0/1 @ 0x29494..0x29520, cleared @ 0x27cd2, 0x4419c8)",
        established: true,
    },
    SlotSpan {
        start: 0x24,
        end: 0x28,
        name: "cooldown days (record+0x24 = [esi-0x2c]: decremented @ 0x27cdd..0x27ce5, preserved across clear_patient @ 0x4076f0)",
        established: true,
    },
    SlotSpan {
        start: 0x28,
        end: 0x2C,
        name: "pending event flag A (record+0x28 = [esi-0x28]: cleared @ 0x27cb3, written @ 0x4325f8, 0x433a02)",
        established: true,
    },
    SlotSpan {
        start: 0x2C,
        end: 0x30,
        name: "daily tick completion mark (record+0x2c = [esi-0x24]: loop set 1 @ 0x427dd9..0x427e1b)",
        established: true,
    },
    SlotSpan {
        start: 0x30,
        end: 0x34,
        name: "pending event flag B (record+0x30 = [esi-0x20]: cleared @ 0x27cbb, tested 1 @ 0x442a1f, 0x445ebd)",
        established: true,
    },
    SlotSpan {
        start: 0x34,
        end: 0x38,
        name: "quarantine lock mark (record+0x34 = [esi-0x1c]: tested/cleared @ 0x4076b3, 0x426ed6, update gate 0 @ 0x294a4)",
        established: true,
    },
    SlotSpan {
        start: 0x38,
        end: 0x3C,
        name: "disposition stage (record+0x38 = [esi-0x18]: stages 7/8 checked @ 0x4431d4, 0x4461ea, 0x446340)",
        established: true,
    },
    SlotSpan {
        start: 0x3C,
        end: 0x40,
        name: "scripted state word (record+0x3c = [esi-0x14]: zeroed @ 0x428e1e, set @ 0x437d0a, checked @ 0x44166e)",
        established: true,
    },
    SlotSpan {
        start: 0x40,
        end: 0x44,
        name: "countdown trigger active flag (record+0x40 = [esi-0x10]: init 1 @ 0x428dfc, pass @ 0x27c82, 0x427885)",
        established: true,
    },
    SlotSpan {
        start: 0x44,
        end: 0x48,
        name: "symptom countdown timer (record+0x44 = [esi-0x0c]: decremented @ 0x27c88, thresholded <=8/5/3 @ 0x427897)",
        established: true,
    },
    SlotSpan {
        start: 0x48,
        end: 0x4C,
        name: "advance branch selector (record+0x48 = [esi-0x08]: cleared/tested @ 0x4076bc, 0x27c7b, 0x294f6)",
        established: true,
    },
    SlotSpan {
        start: 0x4C,
        end: 0x50,
        name: "branch elapsed counter (record+0x4c = [esi-0x04]: incremented @ 0x27c9a..0x27ca8, rendered @ 0x447f5b)",
        established: true,
    },
    SlotSpan {
        start: 0x50,
        end: 0x54,
        name: "physical health stat 0..100 (record+0x50 = [esi+0x00]: pass gate >0 @ 0x27c5a, mutator case 5 @ 0x407eb0)",
        established: true,
    },
    SlotSpan {
        start: 0x54,
        end: 0x58,
        name: "mental sanity stat 0..100 (record+0x54 = [esi+0x04]: pass gate >0 @ 0x27c5f, mutator case 6 @ 0x407efa)",
        established: true,
    },
    SlotSpan {
        start: 0x58,
        end: 0x5C,
        name: "stamina/resistance stat 0..100 (record+0x58 = [esi+0x08]: mutator case 7 @ 0x407fa3, checked @ 0x407c2d, 0x427853)",
        established: true,
    },
    SlotSpan {
        start: 0x5C,
        end: 0x60,
        name: "infection progress 0..100 (record+0x5c = [esi+0x0c]: init @ 0x428eb2, mutator case 8 @ 0x407ff1, gate 100 @ 0x294ff)",
        established: true,
    },
    SlotSpan {
        start: 0x60,
        end: 0x78,
        name: "6 symptom/condition flags (record+0x60..0x78 = [esi+0x10..0x28]: copied @ 0x408b4c..0x408bc2, updated @ 0x4277c9..0x427af8, UI @ 0x442b19)",
        established: true,
    },
    SlotSpan {
        start: 0x78,
        end: 0x7C,
        name: "trust gauge 0..100 (record+0x78 = [esi+0x28] = 0xc4bc684: mutator case 9 @ 0x40803f, cmp 0x64 @ 0x28984, rendered @ 0x442f59)",
        established: true,
    },
    SlotSpan {
        start: 0x7C,
        end: 0x80,
        name: "trust rank marker 0..5 (record+0x7c = [esi+0x2c]: updated @ 0x408077..0x4080d0, cmp 4/5 @ 0x427115, 0x29517)",
        established: true,
    },
    SlotSpan {
        start: 0x80,
        end: 0x84,
        name: "quarantine step/day counter (record+0x80 = [esi+0x30]: inc @ 0x27c78, rendered @ 0x4432d4, gate 30/5 @ 0x4414a7)",
        established: true,
    },
    SlotSpan {
        start: 0x84,
        end: 0x88,
        name: "daily visit/dialogue flag (record+0x84 = [esi+0x34]: set 1 @ 0x409fc5, cleared @ 0x4462cf, checked @ 0x441ef4)",
        established: true,
    },
    SlotSpan {
        start: 0x88,
        end: 0x8C,
        name: "examination count (record+0x88 = [esi+0x38]: inc @ 0x409fe2, gate >=3 @ 0x428720, 0x4434a3)",
        established: true,
    },
    SlotSpan {
        start: 0x8C,
        end: RECORD_BYTES,
        name: "5 patient init baseline words [0,2,2,2,2] (record+0x8c..0xa0 = [esi+0x3c..0x50]: init @ 0x428f8a..0x428fb4, zeroed @ 0x4078c5..0x4078f5)",
        established: true,
    },
];

/// One versioned snapshot: the whole `system.dat` blob plus the port's own
/// serialised state. `port` is an opaque section owned by whoever owns that
/// state; this crate only carries it verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveBlob {
    pub system: SystemTable,
    pub port: Vec<u8>,
}

impl SaveBlob {
    pub fn new(system: SystemTable, port: Vec<u8>) -> Self {
        Self { system, port }
    }

    /// Serialise to the versioned byte form written to a slot file.
    pub fn snapshot(&self) -> Vec<u8> {
        let system = self.system.bytes();
        let mut out = Vec::with_capacity(HEADER_BYTES + system.len() + self.port.len());
        out.extend_from_slice(&SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_SCHEMA.to_le_bytes());
        out.extend_from_slice(&(self.port.len() as u32).to_le_bytes());
        out.extend_from_slice(&system);
        out.extend_from_slice(&self.port);
        out
    }

    /// Decode every section before the caller may replace live state: a
    /// partial or foreign blob leaves the previous state active.
    pub fn restore(bytes: &[u8]) -> Result<Self> {
        let fixed = HEADER_BYTES + data::BLOB_BYTES;
        if bytes.len() < fixed {
            bail!(
                "snapshot length {} < {fixed} (header {HEADER_BYTES} + system.dat {})",
                bytes.len(),
                data::BLOB_BYTES
            );
        }
        if bytes[..8] != SNAPSHOT_MAGIC {
            bail!("snapshot magic {:?} != {:?}", &bytes[..8], SNAPSHOT_MAGIC);
        }
        let schema = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if schema != SNAPSHOT_SCHEMA {
            bail!("snapshot schema {schema} != {SNAPSHOT_SCHEMA}");
        }
        let port_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let expected = fixed + port_len;
        if bytes.len() != expected {
            bail!(
                "snapshot length {} != {expected} (port section {port_len})",
                bytes.len()
            );
        }
        let system = SystemTable::parse(&bytes[HEADER_BYTES..fixed])?;
        Ok(Self {
            system,
            port: bytes[fixed..].to_vec(),
        })
    }
}

fn read_i32(bytes: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("4 bytes"))
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("4 bytes"))
}

fn write_i32(bytes: &mut [u8], offset: usize, value: i32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn build_port_bytes(day: u32, week: u32, record_bytes: &[u8]) -> Vec<u8> {
    let mut port = Vec::with_capacity(PORT_BYTES);
    port.extend_from_slice(&day.to_le_bytes());
    port.extend_from_slice(&week.to_le_bytes());
    port.extend_from_slice(&0u64.to_le_bytes());
    port.extend_from_slice(record_bytes);
    port
}

fn read_i32_array<const N: usize>(bytes: &[u8], offset: usize) -> [i32; N] {
    let mut out = [0i32; N];
    for (idx, word) in out.iter_mut().enumerate() {
        *word = read_i32(bytes, offset + idx * 4);
    }
    out
}

fn write_i32_array<const N: usize>(bytes: &mut [u8], offset: usize, values: &[i32; N]) {
    for (idx, &word) in values.iter().enumerate() {
        write_i32(bytes, offset + idx * 4, word);
    }
}

/// One 12-byte live-feed entry at [`SLOT_LIVE_RECORDS_OFFSET`] (`0xc4bc414`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveFeedEntry {
    pub kind: i32,
    pub unread: i32,
    pub watched: i32,
}

/// One 48-byte (`0x30`) ward/quarantine room entry at [`SLOT_ROOMS_OFFSET`]
/// (`0xc4bc48c`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WardRoomEntry {
    pub occupied: i32,
    pub patient_index: i32,
    pub state: [i32; WARD_ROOM_STATE_WORDS],
    pub button_state: i32,
    pub status: i32,
}

/// One 12-byte item-box cell at [`SLOT_ITEM_BOX_OFFSET`] (`0xc4bce60`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemBoxCell {
    pub id: i32,
    pub count: i32,
    pub occupied: i32,
}

/// One 16-byte commission row at [`SLOT_COMMISSIONS_OFFSET`] (`0xc4bcef0`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommissionEntry {
    pub id: i32,
    pub deadline: i32,
    pub fee: i32,
    pub segment: i32,
}

/// Complete decoded view of one `0xC18`-byte native `save.dat` record.
///
/// Every named field in [`SLOT_SPANS`] is decoded here in little-endian layout.
/// When written back into an existing slot buffer via
/// [`SlotRecordData::encode_into`], unreferenced compiler-reserved gaps
/// (`+0x014..+0x018`, `+0x038..+0x03C`, `+0x078..+0x088`) stay untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotRecordData {
    pub funds: i32,
    pub stage: i32,
    pub day: u32,
    pub week: u32,
    pub security: i32,
    pub outbreak: i32,
    pub outing_story: i32,
    pub prologue_active: i32,
    pub exam_toggle: i32,
    pub day_phase: i32,
    pub saved_day_phase: i32,
    pub story_unlock: i32,
    pub research_points: i32,
    pub skills: [i32; SLOT_SKILL_COUNT],
    pub command_alerts: [i32; SLOT_COMMAND_ALERT_COUNT],
    pub network_alerts: [i32; SLOT_NETWORK_SLOT_COUNT],
    pub network_unlocks: [i32; SLOT_NETWORK_SLOT_COUNT],
    pub exam_items: [i32; SLOT_EXAM_ITEM_COUNT],
    pub outing_destinations: [i32; SLOT_OUTING_DEST_COUNT],
    pub outing_enabled: i32,
    pub event_flags: [i32; SLOT_EVENT_FLAG_COUNT],
    pub live_feed: [LiveFeedEntry; SLOT_LIVE_RECORD_COUNT],
    pub rooms: [WardRoomEntry; SLOT_ROOM_COUNT],
    pub records: RecordBlock,
    pub persons_listed: [i32; SLOT_PERSON_COUNT],
    pub item_box: [ItemBoxCell; SLOT_ITEM_BOX_COUNT],
    pub commissions: [CommissionEntry; SLOT_COMMISSION_COUNT],
}

impl SlotRecordData {
    /// A zeroed record matching the cleared BSS live state block.
    pub const fn zeroed() -> Self {
        Self {
            funds: 0,
            stage: 0,
            day: 0,
            week: 0,
            security: 0,
            outbreak: 0,
            outing_story: 0,
            prologue_active: 0,
            exam_toggle: 0,
            day_phase: 0,
            saved_day_phase: 0,
            story_unlock: 0,
            research_points: 0,
            skills: [0; SLOT_SKILL_COUNT],
            command_alerts: [0; SLOT_COMMAND_ALERT_COUNT],
            network_alerts: [0; SLOT_NETWORK_SLOT_COUNT],
            network_unlocks: [0; SLOT_NETWORK_SLOT_COUNT],
            exam_items: [0; SLOT_EXAM_ITEM_COUNT],
            outing_destinations: [0; SLOT_OUTING_DEST_COUNT],
            outing_enabled: 0,
            event_flags: [0; SLOT_EVENT_FLAG_COUNT],
            live_feed: [LiveFeedEntry {
                kind: 0,
                unread: 0,
                watched: 0,
            }; SLOT_LIVE_RECORD_COUNT],
            rooms: [WardRoomEntry {
                occupied: 0,
                patient_index: 0,
                state: [0; WARD_ROOM_STATE_WORDS],
                button_state: 0,
                status: 0,
            }; SLOT_ROOM_COUNT],
            records: RecordBlock::zeroed(),
            persons_listed: [0; SLOT_PERSON_COUNT],
            item_box: [ItemBoxCell {
                id: 0,
                count: 0,
                occupied: 0,
            }; SLOT_ITEM_BOX_COUNT],
            commissions: [CommissionEntry {
                id: 0,
                deadline: 0,
                fee: 0,
                segment: 0,
            }; SLOT_COMMISSION_COUNT],
        }
    }

    /// Decode one `0xC18`-byte native slot slice.
    pub fn decode(slot_bytes: &[u8]) -> Result<Self> {
        if slot_bytes.len() != SLOT_BLOCK_BYTES {
            bail!(
                "original save.dat slot length {} != {SLOT_BLOCK_BYTES}",
                slot_bytes.len()
            );
        }
        let records = RecordBlock::parse(
            &slot_bytes[SLOT_RECORDS_OFFSET..SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES],
        )?;
        let mut live_feed = [LiveFeedEntry::default(); SLOT_LIVE_RECORD_COUNT];
        for (idx, entry) in live_feed.iter_mut().enumerate() {
            let at = SLOT_LIVE_RECORDS_OFFSET + idx * LIVE_RECORD_BYTES;
            *entry = LiveFeedEntry {
                kind: read_i32(slot_bytes, at),
                unread: read_i32(slot_bytes, at + 4),
                watched: read_i32(slot_bytes, at + 8),
            };
        }
        let mut rooms = [WardRoomEntry::default(); SLOT_ROOM_COUNT];
        for (idx, room) in rooms.iter_mut().enumerate() {
            let at = SLOT_ROOMS_OFFSET + idx * WARD_ROOM_BYTES;
            *room = WardRoomEntry {
                occupied: read_i32(slot_bytes, at),
                patient_index: read_i32(slot_bytes, at + 4),
                state: read_i32_array(slot_bytes, at + 8),
                button_state: read_i32(slot_bytes, at + 0x28),
                status: read_i32(slot_bytes, at + 0x2C),
            };
        }
        let mut item_box = [ItemBoxCell::default(); SLOT_ITEM_BOX_COUNT];
        for (idx, cell) in item_box.iter_mut().enumerate() {
            let at = SLOT_ITEM_BOX_OFFSET + idx * ITEM_BOX_CELL_BYTES;
            *cell = ItemBoxCell {
                id: read_i32(slot_bytes, at),
                count: read_i32(slot_bytes, at + 4),
                occupied: read_i32(slot_bytes, at + 8),
            };
        }
        let mut commissions = [CommissionEntry::default(); SLOT_COMMISSION_COUNT];
        for (idx, row) in commissions.iter_mut().enumerate() {
            let at = SLOT_COMMISSIONS_OFFSET + idx * COMMISSION_ROW_BYTES;
            *row = CommissionEntry {
                id: read_i32(slot_bytes, at),
                deadline: read_i32(slot_bytes, at + 4),
                fee: read_i32(slot_bytes, at + 8),
                segment: read_i32(slot_bytes, at + 12),
            };
        }
        Ok(Self {
            funds: read_i32(slot_bytes, SLOT_FUNDS_OFFSET),
            stage: read_i32(slot_bytes, SLOT_STAGE_OFFSET),
            day: read_u32(slot_bytes, SLOT_DAY_OFFSET),
            week: read_u32(slot_bytes, SLOT_WEEK_OFFSET),
            security: read_i32(slot_bytes, SLOT_SECURITY_OFFSET),
            outbreak: read_i32(slot_bytes, SLOT_OUTBREAK_OFFSET),
            outing_story: read_i32(slot_bytes, SLOT_OUTING_STORY_OFFSET),
            prologue_active: read_i32(slot_bytes, SLOT_PROLOGUE_OFFSET),
            exam_toggle: read_i32(slot_bytes, SLOT_EXAM_TOGGLE_OFFSET),
            day_phase: read_i32(slot_bytes, SLOT_DAY_PHASE_OFFSET),
            saved_day_phase: read_i32(slot_bytes, SLOT_SAVED_PHASE_OFFSET),
            story_unlock: read_i32(slot_bytes, SLOT_STORY_UNLOCK_OFFSET),
            research_points: read_i32(slot_bytes, SLOT_RESEARCH_POINTS_OFFSET),
            skills: read_i32_array(slot_bytes, SLOT_SKILLS_OFFSET),
            command_alerts: read_i32_array(slot_bytes, SLOT_COMMAND_ALERTS_OFFSET),
            network_alerts: read_i32_array(slot_bytes, SLOT_NETWORK_ALERTS_OFFSET),
            network_unlocks: read_i32_array(slot_bytes, SLOT_NETWORK_UNLOCKS_OFFSET),
            exam_items: read_i32_array(slot_bytes, SLOT_EXAM_ITEMS_OFFSET),
            outing_destinations: read_i32_array(slot_bytes, SLOT_OUTING_DESTS_OFFSET),
            outing_enabled: read_i32(slot_bytes, SLOT_OUTING_ENABLED_OFFSET),
            event_flags: read_i32_array(slot_bytes, SLOT_EVENT_FLAGS_OFFSET),
            live_feed,
            rooms,
            records,
            persons_listed: read_i32_array(slot_bytes, SLOT_PERSONS_OFFSET),
            item_box,
            commissions,
        })
    }

    /// Encode every mapped field into an existing `0xC18`-byte buffer, leaving
    /// unreferenced reserved gaps untouched.
    pub fn encode_into(&self, slot_bytes: &mut [u8]) -> Result<()> {
        if slot_bytes.len() != SLOT_BLOCK_BYTES {
            bail!(
                "original save.dat slot length {} != {SLOT_BLOCK_BYTES}",
                slot_bytes.len()
            );
        }
        let record_bytes = self.records.bytes();
        if record_bytes.len() != SLOT_RECORDS_BYTES {
            bail!(
                "record block length {} != {SLOT_RECORDS_BYTES}",
                record_bytes.len()
            );
        }
        write_i32(slot_bytes, SLOT_FUNDS_OFFSET, self.funds);
        write_i32(slot_bytes, SLOT_STAGE_OFFSET, self.stage);
        write_u32(slot_bytes, SLOT_DAY_OFFSET, self.day);
        write_u32(slot_bytes, SLOT_WEEK_OFFSET, self.week);
        write_i32(slot_bytes, SLOT_SECURITY_OFFSET, self.security);
        write_i32(slot_bytes, SLOT_OUTBREAK_OFFSET, self.outbreak);
        write_i32(slot_bytes, SLOT_OUTING_STORY_OFFSET, self.outing_story);
        write_i32(slot_bytes, SLOT_PROLOGUE_OFFSET, self.prologue_active);
        write_i32(slot_bytes, SLOT_EXAM_TOGGLE_OFFSET, self.exam_toggle);
        write_i32(slot_bytes, SLOT_DAY_PHASE_OFFSET, self.day_phase);
        write_i32(slot_bytes, SLOT_SAVED_PHASE_OFFSET, self.saved_day_phase);
        write_i32(slot_bytes, SLOT_STORY_UNLOCK_OFFSET, self.story_unlock);
        write_i32(slot_bytes, SLOT_RESEARCH_POINTS_OFFSET, self.research_points);
        write_i32_array(slot_bytes, SLOT_SKILLS_OFFSET, &self.skills);
        write_i32_array(slot_bytes, SLOT_COMMAND_ALERTS_OFFSET, &self.command_alerts);
        write_i32_array(slot_bytes, SLOT_NETWORK_ALERTS_OFFSET, &self.network_alerts);
        write_i32_array(slot_bytes, SLOT_NETWORK_UNLOCKS_OFFSET, &self.network_unlocks);
        write_i32_array(slot_bytes, SLOT_EXAM_ITEMS_OFFSET, &self.exam_items);
        write_i32_array(
            slot_bytes,
            SLOT_OUTING_DESTS_OFFSET,
            &self.outing_destinations,
        );
        write_i32(slot_bytes, SLOT_OUTING_ENABLED_OFFSET, self.outing_enabled);
        write_i32_array(slot_bytes, SLOT_EVENT_FLAGS_OFFSET, &self.event_flags);
        for (idx, entry) in self.live_feed.iter().enumerate() {
            let at = SLOT_LIVE_RECORDS_OFFSET + idx * LIVE_RECORD_BYTES;
            write_i32(slot_bytes, at, entry.kind);
            write_i32(slot_bytes, at + 4, entry.unread);
            write_i32(slot_bytes, at + 8, entry.watched);
        }
        for (idx, room) in self.rooms.iter().enumerate() {
            let at = SLOT_ROOMS_OFFSET + idx * WARD_ROOM_BYTES;
            write_i32(slot_bytes, at, room.occupied);
            write_i32(slot_bytes, at + 4, room.patient_index);
            write_i32_array(slot_bytes, at + 8, &room.state);
            write_i32(slot_bytes, at + 0x28, room.button_state);
            write_i32(slot_bytes, at + 0x2C, room.status);
        }
        slot_bytes[SLOT_RECORDS_OFFSET..SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES]
            .copy_from_slice(&record_bytes);
        write_i32_array(slot_bytes, SLOT_PERSONS_OFFSET, &self.persons_listed);
        for (idx, cell) in self.item_box.iter().enumerate() {
            let at = SLOT_ITEM_BOX_OFFSET + idx * ITEM_BOX_CELL_BYTES;
            write_i32(slot_bytes, at, cell.id);
            write_i32(slot_bytes, at + 4, cell.count);
            write_i32(slot_bytes, at + 8, cell.occupied);
        }
        for (idx, row) in self.commissions.iter().enumerate() {
            let at = SLOT_COMMISSIONS_OFFSET + idx * COMMISSION_ROW_BYTES;
            write_i32(slot_bytes, at, row.id);
            write_i32(slot_bytes, at + 4, row.deadline);
            write_i32(slot_bytes, at + 8, row.fee);
            write_i32(slot_bytes, at + 12, row.segment);
        }
        Ok(())
    }

    /// Encode this record onto a fresh zeroed `0xC18`-byte buffer.
    pub fn encode_zeroed(&self) -> [u8; SLOT_BLOCK_BYTES] {
        let mut out = [0u8; SLOT_BLOCK_BYTES];
        self.encode_into(&mut out)
            .expect("fixed SLOT_BLOCK_BYTES buffer");
        out
    }

    /// Copy the `GameState`-owned fields (`day`, `week`, `records`) into this
    /// slot snapshot without disturbing any other native field.
    pub fn apply_game_state<H: RecordHook>(&mut self, game: &GameState<H>) {
        self.day = game.day().day();
        self.week = game.week();
        self.records = game.records().clone();
    }

    /// Build a live [`GameState`] from this slot's `day`, `week` and 13 patient
    /// records (`passes` starts at `0`, since native `save.dat` has no pass
    /// counter).
    pub fn restore_game_state<H: RecordHook>(
        &self,
        system: SystemTable,
        hook: H,
    ) -> Result<GameState<H>> {
        let mut game = GameState::new(system, hook);
        let port = build_port_bytes(self.day, self.week, &self.records.bytes());
        game.restore_port(&port)?;
        Ok(game)
    }
}

impl Default for SlotRecordData {
    fn default() -> Self {
        Self::zeroed()
    }
}

/// One original `save.dat` image: 21 records of `0xC18` bytes, carried
/// byte-for-byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalSaveDat {
    bytes: Vec<u8>,
}

impl OriginalSaveDat {
    /// Validate the file's only structural fact. `save.dat` has no header and
    /// no in-file version, so any length other than the profile's 65,016 bytes
    /// (21 x `0xC18`) is an unknown version and fails by name before anything
    /// is written.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != SAVE_DAT_BYTES {
            bail!(
                "original save.dat version unknown: {} bytes, expected {SAVE_DAT_BYTES} = {SAVE_DAT_SLOTS} x {SLOT_BLOCK_BYTES} (0xFDF8 @ 0x40f56, base 0x{SAVE_DAT_BASE_VA:08x})",
                bytes.len()
            );
        }
        Ok(Self {
            bytes: bytes.to_vec(),
        })
    }

    /// A zero-filled 65,016-byte image ready to populate via
    /// [`OriginalSaveDat::encode_slot`] or
    /// [`OriginalSaveDat::export_game_state`].
    pub fn zeroed() -> Self {
        Self {
            bytes: vec![0u8; SAVE_DAT_BYTES],
        }
    }

    /// The image exactly as it was read or updated.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn slot_range(slot: usize) -> Result<Range<usize>> {
        if slot >= SAVE_DAT_SLOTS {
            bail!(
                "original save.dat record {slot} outside 0..{SAVE_DAT_SLOTS} (21 x 0xc18 @ 0x{SAVE_DAT_BASE_VA:08x})"
            );
        }
        let start = slot * SLOT_BLOCK_BYTES;
        Ok(start..start + SLOT_BLOCK_BYTES)
    }

    /// One `0xC18` record by index, uninterpreted.
    pub fn slot(&self, slot: usize) -> Result<&[u8]> {
        let range = Self::slot_range(slot)?;
        Ok(&self.bytes[range])
    }

    /// The day word (`+0x008`) of one record.
    pub fn slot_day(&self, slot: usize) -> Result<u32> {
        let record = self.slot(slot)?;
        Ok(read_u32(record, SLOT_DAY_OFFSET))
    }

    /// The week / action-slot word (`+0x00C`) of one record.
    pub fn slot_week(&self, slot: usize) -> Result<u32> {
        let record = self.slot(slot)?;
        Ok(read_u32(record, SLOT_WEEK_OFFSET))
    }

    /// Decode all named fields of one `0xC18` record into [`SlotRecordData`].
    pub fn decode_slot(&self, slot: usize) -> Result<SlotRecordData> {
        SlotRecordData::decode(self.slot(slot)?)
    }

    /// Write [`SlotRecordData`] into one `0xC18` slot while preserving
    /// unreferenced reserved bytes in that slot and every other slot verbatim.
    pub fn encode_slot(&mut self, slot: usize, data: &SlotRecordData) -> Result<()> {
        let range = Self::slot_range(slot)?;
        let mut scratch = self.bytes[range.clone()].to_vec();
        data.encode_into(&mut scratch)?;
        self.bytes[range].copy_from_slice(&scratch);
        Ok(())
    }

    /// Construct a live [`GameState`] from one `save.dat` record (`day`,
    /// `week` and 13 patient records) and the supplied `system.dat` table and
    /// record hook. Port-only `passes` starts at `0`.
    pub fn restore_game_state<H: RecordHook>(
        &self,
        slot: usize,
        system: SystemTable,
        hook: H,
    ) -> Result<GameState<H>> {
        let mut game = GameState::new(system, hook);
        self.load_into_game_state(slot, &mut game)?;
        Ok(game)
    }

    /// Replace an existing [`GameState`]'s `day`, `week`, and `records` from one
    /// `save.dat` record (`passes` resets to `0`). Fails atomically before
    /// modifying `game` if `slot` is out of range or `records` fails parsing.
    pub fn load_into_game_state<H: RecordHook>(
        &self,
        slot: usize,
        game: &mut GameState<H>,
    ) -> Result<()> {
        let record = self.slot(slot)?;
        let port = build_port_bytes(
            read_u32(record, SLOT_DAY_OFFSET),
            read_u32(record, SLOT_WEEK_OFFSET),
            &record[SLOT_RECORDS_OFFSET..SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES],
        );
        game.restore_port(&port)
    }

    /// Write a live [`GameState`]'s `day`, `week` and `records` back into one
    /// `save.dat` slot, keeping every other field in that slot and every other
    /// slot in the image verbatim.
    pub fn export_game_state<H: RecordHook>(
        &mut self,
        slot: usize,
        game: &GameState<H>,
    ) -> Result<()> {
        let range = Self::slot_range(slot)?;
        let record_bytes = game.records().bytes();
        if record_bytes.len() != SLOT_RECORDS_BYTES {
            bail!(
                "GameState record block length {} != {SLOT_RECORDS_BYTES}",
                record_bytes.len()
            );
        }
        let target = &mut self.bytes[range];
        write_u32(target, SLOT_DAY_OFFSET, game.day().day());
        write_u32(target, SLOT_WEEK_OFFSET, game.week());
        target[SLOT_RECORDS_OFFSET..SLOT_RECORDS_OFFSET + SLOT_RECORDS_BYTES]
            .copy_from_slice(&record_bytes);
        Ok(())
    }
}

/// Construct a [`GameState`] from one native `save.dat` slot.
pub fn restore_game_state<H: RecordHook>(
    image: &OriginalSaveDat,
    slot: usize,
    system: SystemTable,
    hook: H,
) -> Result<GameState<H>> {
    image.restore_game_state(slot, system, hook)
}

/// Load one native `save.dat` slot into an active [`GameState`].
pub fn load_original_slot<H: RecordHook>(
    image: &OriginalSaveDat,
    slot: usize,
    game: &mut GameState<H>,
) -> Result<()> {
    image.load_into_game_state(slot, game)
}

/// Export an active [`GameState`] back into one native `save.dat` slot.
pub fn export_original_slot<H: RecordHook>(
    image: &mut OriginalSaveDat,
    slot: usize,
    game: &GameState<H>,
) -> Result<()> {
    image.export_game_state(slot, game)
}

/// Import one original `save.dat` into the client's Save namespace.
///
/// Validation precedes any write: a foreign length (unknown version) fails
/// before `storage` is touched, so a rejected import leaves the previous state
/// exactly as it was. The commit is one `write_atomic` blob on `Mount::Save`;
/// the installation directory is never a destination.
pub fn import_original(
    host: &mut dyn HostServices,
    client: ClientId,
    bytes: &[u8],
) -> Result<OriginalSaveDat> {
    let image = OriginalSaveDat::parse(bytes)?;
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, ORIGINAL_SAVE_FILE)?;
    storage.write_atomic(&path, image.bytes())?;
    Ok(image)
}

/// The imported original image, if one was committed; a corrupt or foreign
/// file fails by name instead of being returned half-read.
pub fn read_original(
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<Option<OriginalSaveDat>> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, ORIGINAL_SAVE_FILE)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(OriginalSaveDat::parse(&bytes)?)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// One snapshot destination in the client's Save namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// A `DATA  %d` slot (`0x24270`); the number comes from the UI layer.
    Numbered(u32),
    /// The 60-second autosave destination (`-AUTOSAVE-`, `0x27cfb`).
    Autosave,
}

impl Slot {
    /// Port-side file name inside the client's Save namespace. The native slot
    /// count is not established by the probe, so any `u32` id is accepted.
    ///
    /// The `prison_` prefix keeps the title archive's namespace: renaming it to
    /// the engine id would orphan every save written by the implemented archive.
    pub fn file_name(self) -> String {
        match self {
            Self::Numbered(slot) => format!("prison_{slot:03}.sav"),
            Self::Autosave => "prison_autosave.sav".to_owned(),
        }
    }
}

/// The word inside `system.dat` that names the most recently written slot.
///
/// The slot writer stores the record index there (`mov [this+0xfe08], slot` @
/// `0x430b07`, i.e. `system.dat[0]`) before it rewrites the table; the delete
/// path replaces it with `-1` when it removes that record (`0x4310be`). The
/// word is the native only mutable metadata of the file, so it is kept
/// byte-faithful rather than dropped or moved into the snapshot header.
pub const LAST_SLOT_WORD: usize = 0;
/// What the delete path stores when it removes the tracked record (`-1` at
/// `0x4310be`).
pub const NO_LAST_SLOT: u32 = u32::MAX;

/// The native record index a slot addresses: the autosave is record 0
/// (`-AUTOSAVE-` at `0x424b95`), a numbered slot keeps its number.
pub const fn slot_word(slot: Slot) -> u32 {
    match slot {
        Slot::Numbered(slot) => slot,
        Slot::Autosave => 0,
    }
}

/// The tracked last-slot word (`system.dat[0]`).
pub fn last_slot(table: &SystemTable) -> Result<u32> {
    table.word(LAST_SLOT_WORD)
}

/// The write path's metadata store (`0x430b07`): `system.dat[0] = slot`.
///
/// The caller applies this to the live table before building the blob, so the
/// record carries the same word the native `fwrite` of `system.dat` would.
pub fn record_last_slot(table: &mut SystemTable, slot: Slot) -> Result<u32> {
    let word = slot_word(slot);
    table.set_word(LAST_SLOT_WORD, word)?;
    Ok(word)
}

/// The delete path's metadata store (`0x4310be`): when the tracked word names
/// the record being removed, store `-1`. Returns whether the word changed; a
/// word naming another record keeps its value.
pub fn release_last_slot(table: &mut SystemTable, slot: Slot) -> Result<bool> {
    if last_slot(table)? != slot_word(slot) {
        return Ok(false);
    }
    table.set_word(LAST_SLOT_WORD, NO_LAST_SLOT)?;
    Ok(true)
}

/// Write one slot. The host's client-scoped Save namespace is the only
/// destination; a slot write is one atomic blob.
///
/// The native slot writer (`0x430a90`) also stores the record index in
/// `system.dat[0]` (`0x430b07`); a caller reproducing that write calls
/// [`record_last_slot`] on the live table first, so the blob it commits here
/// carries the same word.
pub fn write_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
    blob: &SaveBlob,
) -> Result<()> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, &slot.file_name())?;
    storage.write_atomic(&path, &blob.snapshot())?;
    Ok(())
}

/// Clear one record (`0x430b60`): the slot file is removed from the client
/// Save namespace (a cleared `save.dat` record is an absent one here) and the
/// tracked last-slot word is released when it names this slot. Returns whether
/// the word changed; the installation is never a destination.
pub fn clear_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
    table: &mut SystemTable,
) -> Result<bool> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, &slot.file_name())?;
    match storage.remove(&path) {
        Ok(()) | Err(crysirror_core::Error::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    release_last_slot(table, slot)
}

/// Load one record back over the live block (`0x40856a` / `rep movsl` at
/// `0x4085bc`).
///
/// The record is validated in full before the live rules state changes, so a
/// corrupt slot leaves the running session exactly as it was. The record
/// carries its own `system.dat` section; that table is returned for the caller
/// to swap, because the native load restores the block and the save path's
/// metadata together. `None` means the record is empty and nothing was touched.
pub fn load_slot<H: crate::rules::RecordHook>(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
    game: &mut crate::rules::GameState<H>,
) -> Result<Option<SystemTable>> {
    let Some(blob) = read_slot(host, client, slot)? else {
        return Ok(None);
    };
    game.restore_port(&blob.port)?;
    Ok(Some(blob.system))
}

/// Read one slot; a missing file is `None`, a corrupt one fails by name
/// without touching any live state.
pub fn read_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: Slot,
) -> Result<Option<SaveBlob>> {
    let storage = host.storage(client)?;
    let path = VfsPath::new(Mount::Save, &slot.file_name())?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(SaveBlob::restore(&bytes)?)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The original-save bytes entry without a host: `system.dat` is admitted and
/// `save.dat` is pointed at [`import_original`], which needs the client Save
/// mount. This function cannot write, so it does not accept the 65,016-byte
/// image itself.
pub fn import_original_save(bytes: &[u8]) -> Result<SystemTable> {
    if bytes.len() == data::BLOB_BYTES {
        return SystemTable::parse(bytes);
    }
    if bytes.len() == SAVE_DAT_BYTES {
        bail!(
            "original save.dat import writes the client Save mount and needs HostServices: call save::import_original; this bytes-only entry carries system.dat ({})",
            data::BLOB_BYTES
        );
    }
    bail!(
        "original save length {} is neither system.dat ({}) nor save.dat ({SAVE_DAT_BYTES})",
        bytes.len(),
        data::BLOB_BYTES
    )
}

/// Original `system.dat` bytes out; the blob is already the native form.
pub fn export_original_save(table: &SystemTable) -> Vec<u8> {
    table.bytes()
}
