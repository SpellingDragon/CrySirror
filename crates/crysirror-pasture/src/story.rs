// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Story presentation for the implemented title archive (`prison-i386-2026-06`).
//!
//! A dialogue line is a pool segment addressed by its RVA-derived id
//! ([`crate::text::TextTable`]), formatted with the segment's own `%d`/`%s`
//! conversions, shaped by the shared text service, wrapped to the fixed display
//! width and then waited on with [`VmYield::WaitForInput`]. No text is stored
//! here: a line is an id plus borrowed values, and a page keeps the id and the
//! glyph geometry only.
//!
//! The story itself is a static record stream inside the exe `.data` (design
//! `unsupported-engines` 08.15/08.18): 24-byte records stepped on the page's own
//! grid, with the kind word at `+0x00`. A page runs from its base to the `0x16`
//! boundary; the record behind the boundary is only the next page-base
//! candidate. The implemented record kinds are: 0 a text line (`+0x14` a text
//! pointer, `+0x0c` the voice word), 1 a speaker record (`+0x10` the name
//! pointer, `0` is a measured null), `2`/`3`/`4`/`0x0b`/`0x0c`/`0x0d`/`0x11`/`0x14`
//! a command (`+0x04`/`+0x08`/`+0x0c` words), `0x0a`/`0x10` markers, `6`–`9` a choice of 2–5 options (one
//! `+0x14` label pointer per consecutive record) and `0x16` the page boundary.
//! The first scene's table sits at VA `0x488a78`; [`ScriptPage`] rebuilds one
//! page from the user's own executable bytes at run time, and
//! [`Story::open_page`] presents its first line. Nothing textual is embedded
//! here either: a rebuilt step is kind, voice, argument, a speaker pointer or a
//! pool/text-run id.
//!
//! Evidence (static read of the installed binary; the program is never
//! executed):
//!
//! * the pool carries no `\n` and no control unit anywhere (census in
//!   `docs/native-api/pasture.md` §4.3, reproduced by
//!   [`crate::text::scan_pool`]), so a row break can only come from the fixed
//!   display width. The shaper is therefore asked for [`SIMPLE_TEXT_LAYOUT`],
//!   the profile whose `simple-horizontal-unwrapped-v1` counterpart is
//!   documented as carrying the same metrics *without* automatic width
//!   wrapping (`crysirror_core::service`);
//! * the choice menu is a hit-rectangle list: the native screens test the
//!   pointer with `PtInRect` against each entry (menu bodies `0x2b990`,
//!   `0x2f7a0` and `0x17780`). An entry's label is another pool id, never a
//!   stored string, because no text enters the repository;
//! * the line loop (`0x38d40`–`0x38ff7`): the body reads the current record's
//!   `+0x14` text pointer into `obj+0x14`, walks it to its NUL and divides by
//!   two for the stored UTF-16 length (`0x38eea`–`0x38f01`). While the reveal
//!   counter `obj+0x38` is below that length it adds one unit per tick
//!   (`inc eax` at `0x38f07`); the Ctrl key-up bytes fill it to the length
//!   (`0x38f21`–`0x38f3f`). The confirm mask — the left press byte `0x4a3ff1`
//!   or the Ctrl key-up bytes `0x4a3d8a/8b` — is only read once the reveal is
//!   complete (`0x38f47`); the confirm then tests the *next* record's kind
//!   for `0x16` (`cmp …,0x16` at RVA `0x38f6f`), consumes speaker records in
//!   place (`0x436ced`) and dispatches the scheduler on the base boundary;
//! * the page scheduler RVA `0x315a0` is one function with two dispatch
//!   spines, both keyed on the *current page base* (`[obj+0x0c]`), not on the
//!   record behind the boundary: the presentation spine at `0x315c6`
//!   (`cmp edx`, 196 keys, landing at the shared tail `0x35f1a`) and the tail
//!   spine at `0x35f1a` (`cmp eax`, 67 keys). [`crate::schedule::ROWS`] is
//!   the decoded census over all 263 keys, evaluated against live game state
//!   via [`crate::schedule::evaluate_rows`]. A row that loads a page through
//!   `0x431120` continues the walk at the loaded base from the same
//!   executable bytes; the measured first-scene chain is `0x488a78` ->
//!   (se 7, transition 1, the 440/510 overlay) -> `0x488ad8` -> loads
//!   `0x488ec8` (transition `0x10`, the 1207/299 anchor) -> end;
//! * the five text-heavy bodies `0x42c9f`, `0x10000a` (`0x1000a`), `0x1baa0`,
//!   `0xf1bd` and `0x421d5` resolve to their recovered subsystems via
//!   [`resolve_scene`] (`trust-screen`, `examination-flow`, `shop-economy`), and
//!   the story body's per-record command state machine (`0x36bd0`, kinds
//!   2/3/4/`0x0a`/`0x0b`/`0x0c`/`0x0d`/`0x11`/`0x14`) plus its page-special
//!   arms (`0x43b120`–`0x43ce00`) execute directly on the live script state;
//! * no record kind carries a picture, and the pages the intro/prologue walk
//!   plays carry none of the command or effect kinds at all: the census in
//!   `docs/native-api/pasture.md` §16 counts kinds `0x00`/`0x01`/`0x07`/
//!   `0x0a`/`0x0c`/`0x10`/`0x16` on them, [`KIND_ARMS`] records every arm of
//!   the state machine with its RVA, and the story frame's draws are the black
//!   clear (`0x425dce`/`0x425de3`, colour `0x477780` = 0,0,0,1) plus coloured
//!   quads (`0x406690`) and text (`0x44c0dc`/`0x406770`). The effect arm
//!   [`KIND_EFFECT`] writes the effect object `0xc4bebac`, whose draw body
//!   `0x42d2d0` composes the same quads and text — never a `pic\*.tad`
//!   picture, so the port draws no background for a scripted page.
//!
//! The only presentation seam is [`TextService::layout`]: this module hands the
//! shared shaper one [`TextRun`] and never shapes or rasterises a glyph itself.
//! It is also handed no [`crysirror_core::service::HostServices`] handle, so no
//! write path exists in this module at all.

use std::{ops::Range, sync::Arc};

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    service::{Glyph, SIMPLE_TEXT_LAYOUT, TextService},
    state::{Color, Rect, TextRun},
    vm::VmYield,
};

use crate::schedule;
use crate::text::{PeImage, TextSegment, TextTable};

/// Behaviour name for dialogue display and per-scene text sequencing.
pub const SCENE_BEHAVIOUR: &str = "dialogue display and per-scene text sequencing";

/// The five text-heavy scene bodies catalogued by the §4.3 probe (`0x42c9f`,
/// `0x10000a` legacy alias for `0x1000a`, `0x1baa0`, `0xf1bd`, `0x421d5`).
pub const DIALOGUE_SCENES: [u32; 5] = [0x42c9f, 0x10000a, 0x1baa0, 0xf1bd, 0x421d5];

/// Subsystem resolved for one of the five measured scene-body anchors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneBody {
    /// `0x42c9f`: trust/relationship panel (`rules::trust`).
    TrustScreen,
    /// `0x1000a` (transcribed as `0x10000a` in early §4.3): examination confirm screen (`examination`).
    ExaminationConfirm,
    /// `0x1baa0`: network sub-page 1 shop room (`rooms::ShopRoom`).
    ShopRoom,
    /// `0xf1bd`: examination site selection / draw body (`examination`).
    ExaminationBody,
    /// `0x421d5`: patient detail card draw body (`rules::trust` / `patient-records`).
    PatientDetailCard,
}

impl SceneBody {
    /// Canonical `.text` RVA for this scene body.
    pub const fn rva(self) -> u32 {
        match self {
            Self::TrustScreen => 0x42c9f,
            Self::ExaminationConfirm => 0x1000a,
            Self::ShopRoom => 0x1baa0,
            Self::ExaminationBody => 0xf1bd,
            Self::PatientDetailCard => 0x421d5,
        }
    }

    /// Behaviour row in `rules::BEHAVIOURS` covering this body.
    pub const fn behaviour(self) -> &'static str {
        match self {
            Self::TrustScreen | Self::PatientDetailCard => "trust-screen",
            Self::ExaminationConfirm | Self::ExaminationBody => "examination-flow",
            Self::ShopRoom => "shop-economy",
        }
    }
}

/// One pixel in 26.6 fixed point: 64 units per pixel, the unit of [`Glyph`]
/// positions.
const FIXED_ONE: i64 = 64;

/// Resolve a scene-body RVA onto its recovered subsystem, failing by name for
/// any RVA outside the five measured text-heavy bodies.
pub fn resolve_scene(rva: u32) -> Result<SceneBody> {
    match rva {
        0x42c9f => Ok(SceneBody::TrustScreen),
        0x1000a | 0x10000a => Ok(SceneBody::ExaminationConfirm),
        0x1baa0 => Ok(SceneBody::ShopRoom),
        0xf1bd => Ok(SceneBody::ExaminationBody),
        0x421d5 => Ok(SceneBody::PatientDetailCard),
        _ => bail!(
            "unknown dialogue scene {rva:#010x}: it is not one of the profile's scene bodies \
             {DIALOGUE_SCENES:?} ({SCENE_BEHAVIOUR}, probe §4.3)"
        ),
    }
}

/// Resolve a scene-body RVA to its recovered [`SceneBody`] (or fail by name for
/// an unknown RVA).
pub fn open_scene(rva: u32) -> Result<SceneBody> {
    resolve_scene(rva)
}

/// One `wsprintfW` substitution a line supplies for its segment's conversions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatValue<'a> {
    /// A `%d` conversion.
    Int(i32),
    /// A `%s` conversion; the text must carry no control unit, since the pool
    /// never carries one and a newline would make the row break source-driven.
    Text(&'a str),
}

/// Substitute `values` into `segment` in order; `%%` emits one `%`.
///
/// The census sees only `%d` and `%s` (11 and 21 segments, probe §4.3), so any
/// other conversion is an unknown call site and fails by name rather than
/// passing through, and the value count must match the conversion count.
pub fn format_segment(segment: &TextSegment, values: &[FormatValue<'_>]) -> Result<String> {
    let id = segment.id();
    let mut out = String::with_capacity(segment.text().len());
    let mut rest = segment.text().chars();
    let mut used = 0usize;
    while let Some(character) = rest.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        let Some(conversion) = rest.next() else {
            bail!("text segment {id:#010x} ends with a lone '%'");
        };
        match conversion {
            '%' => out.push('%'),
            'd' => {
                match values.get(used) {
                    Some(FormatValue::Int(value)) => out.push_str(&value.to_string()),
                    Some(FormatValue::Text(_)) => bail!(
                        "text segment {id:#010x} conversion {} is %d but the value is text",
                        used + 1
                    ),
                    None => bail!(
                        "text segment {id:#010x} ran out of values at conversion {}",
                        used + 1
                    ),
                }
                used += 1;
            }
            's' => {
                match values.get(used) {
                    Some(FormatValue::Text(value)) => out.push_str(value),
                    Some(FormatValue::Int(_)) => bail!(
                        "text segment {id:#010x} conversion {} is %s but the value is an integer",
                        used + 1
                    ),
                    None => bail!(
                        "text segment {id:#010x} ran out of values at conversion {}",
                        used + 1
                    ),
                }
                used += 1;
            }
            other => bail!("text segment {id:#010x} carries the unknown conversion '%{other}'"),
        }
    }
    if used != values.len() {
        bail!(
            "text segment {id:#010x} has {used} conversions but {} values were supplied",
            values.len()
        );
    }
    if out.chars().any(char::is_control) {
        bail!("text segment {id:#010x} formats to a control unit, which the pool never carries");
    }
    Ok(out)
}

/// One displayed line: the pool id plus the values its conversions consume.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    /// Segment id (the RVA-derived id from [`TextTable`]).
    pub segment: u32,
    /// Substitutions for the segment's conversions, in order.
    pub values: &'a [FormatValue<'a>],
}

/// Where and how a line is displayed.
///
/// The probe measures no text-area rectangle (its §4.3 wrapping row is a
/// behaviour estimate, not geometry), so the caller supplies the rectangle and
/// this module never invents display geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    /// Host font alias the shared shaper resolves.
    pub font: String,
    /// Em size in pixels.
    pub size_px: u16,
    /// Display rectangle; its width is the fixed wrap width.
    pub bounds: Rect,
    /// Glyph colour.
    pub color: Color,
}

/// One wrapped display row: a half-open glyph range in [`Page::glyphs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Glyph indices this row covers.
    pub glyphs: Range<usize>,
    /// Baseline of the row in 26.6 units.
    pub baseline_26_6: i32,
    /// Row width from the first glyph origin to the last glyph advance.
    pub advance_26_6: i32,
}

/// One presented page: the segment id and its wrapped rows.
///
/// The formatted text goes to the shaper and is not retained, so a page holds
/// ids and geometry only and never borrows the table it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// Segment id the page presents.
    pub segment: u32,
    /// Wrapped rows in display order.
    pub rows: Vec<Row>,
    /// Shared-layout glyphs in logical order.
    pub glyphs: Vec<Glyph>,
}

/// One menu entry: its label is another pool id, never stored text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuItem {
    /// Segment id of the entry's label.
    pub label: u32,
    /// Hit rectangle the native `PtInRect` sites test.
    pub rect: Rect,
}

/// The choice menu as the hit-rectangle list the native screens test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    items: Vec<MenuItem>,
}

impl Menu {
    /// A menu with no entry can never be hit, so it is a caller bug rather
    /// than a state: refusing it keeps an empty menu from waiting forever.
    pub fn new(items: Vec<MenuItem>) -> Result<Self> {
        if items.is_empty() {
            bail!("a choice menu needs at least one hit rectangle (bodies 0x2b990/0x2f7a0/0x17780)");
        }
        Ok(Self { items })
    }

    /// Entries in display order.
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// The entry under a client point, with `PtInRect` semantics (`0x25bad`):
    /// left and top are inclusive, right and bottom are exclusive.
    pub fn hit(&self, x: i32, y: i32) -> Option<&MenuItem> {
        let (px, py) = (i64::from(x), i64::from(y));
        self.items.iter().find(|item| {
            let left = i64::from(item.rect.x);
            let top = i64::from(item.rect.y);
            let right = left + i64::from(item.rect.width);
            let bottom = top + i64::from(item.rect.height);
            px >= left && px < right && py >= top && py < bottom
        })
    }
}

// ---------------------------------------------------------------------------
// The `.data` script table and its page model (design 08.15)
// ---------------------------------------------------------------------------

/// RVA of the first scene (intro) script table in `.data` (VA `0x488a78`).
///
/// The controller's start arm pushes the VA at RVA `0x82b4` and the script
/// loader at RVA `0x31120` stores it as the script object's current table
/// (`[obj+0x0c]`), so the address is both the new game's entry and the first
/// page's native dispatch key.
pub const INTRO_SCENE_RVA: u32 = 0x88a78;

/// RVA of the start controller's first event page (VA `0x488340`).
///
/// The controller's destination-4 phase-1 arm (`0x4088f6`, `push 0x488340`;
/// `0x408900`, `call 0x431120`) is the only static loader of this table. Its
/// boundary row (`0x488340`, case `0x31ba9`) stores transition `0x0f` at
/// `0x31bb1`, the value the prologue body's gate consumes.
pub const PROLOGUE_BRIEFING_RVA: u32 = 0x88340;

/// RVA of the prologue page the transition-`0x0f` gate loads (VA `0x488ad8`).
///
/// The gate is in the prologue body (`0x1b290`): `0x1b909` tests the intro
/// flag `0xc4bc338 == 1` and transition `0xc4bdf6c == 0x0f`, `0x1b91b` pushes
/// `0x488ad8`, `0x1b925` clears the transition and `0x1b92f` calls the loader
/// `0x431120`; the second gate at `0x1ba3f`/`0x1ba48` tests the transition
/// alone. Its boundary row (case `0x31bbd`) loads the next page `0x488ec8`
/// (`0x31bc5`/`0x31bcf`).
pub const PROLOGUE_PAGE_RVA: u32 = 0x88ad8;

/// RVA of the prologue page whose boundary row stores transition `0x10`
/// (VA `0x488ec8`, case `0x31bed`: store `0x31bf5`, overlay `0x31c09`-`0x31c2d`).
pub const PROLOGUE_TAIL_RVA: u32 = 0x88ec8;

/// The transition value the prologue gate consumes (`0x0f` at `0x1b912` and
/// `0x1ba3f`).
pub const PROLOGUE_GATE_TRANSITION: u32 = 0x0f;

/// The two measured gate addresses, carried by their named failures.
pub const PROLOGUE_GATE_RVAS: [u32; 2] = [0x1b909, 0x1ba3f];

/// RVA of the prologue tutorial page (VA `0x488100`).
///
/// The first rest screen's sub-state 1 pushes it at RVA `0x1745c` (`0x41745c`),
/// and the info pages the page's own choice loads return to it at record index
/// 9 (`0x43bfcd`/`0x43bfdf` → `0x43cb2f`, index store `0x43cb3e`).
pub const TUTORIAL_PAGE_RVA: u32 = 0x88100;

/// The tutorial page's choice record index (the return arm stores `9` at
/// `0x43cb3e`; the group's first record is the page's tenth).
pub const TUTORIAL_CHOICE_INDEX: usize = 9;

/// Record kinds the line bodies consume without presenting a line: `0x0a` sets
/// `sub_state = 0x0a`, resets `obj+0xb0`, resolves CG/effect words and unlocks
/// the CG (`0x436d0d`); `0x10` sets `sub_state = 6` (`0x4390e9`).
pub const KIND_MARKERS: [u32; 2] = [0x0a, 0x10];

/// Bytes per script record: `lea ecx,[eax+eax*2]` then `[eax+ecx*8+…]`
/// (RVA `0x438d9c`/`0x438da2`) scales the line index by `3 * 8 = 24`.
pub const SCRIPT_RECORD_BYTES: usize = 0x18;

/// Record kind at `+0x00`: a text line whose `+0x14` addresses a stored text
/// run and whose `+0x0c` word is the voice id.
pub const KIND_TEXT: u32 = 0;
/// Record kind at `+0x00`: a speaker record whose `+0x10` word addresses the
/// speaker's UTF-16 name run (`0` is a measured null pointer, record
/// `0x088c88`). The record is not an abstract scene command: the measured
/// names (`0x452424`, `0x44d7ac`, `0x44d888`) are `.rdata` runs, and the
/// one-unit ones fall below the pool's two-unit admission, so the pointer is
/// read in place.
pub const KIND_SPEAKER: u32 = 1;
/// Command record kinds consumed by the story body `0x36bd0` (`2`, `0x0c`,
/// `0x0d`, `3`, `4`, `0x0b`, `0x14`). Notice `0x0c` stays at index `1`.
pub const KIND_COMMANDS: [u32; 7] = [2, 0x0c, 0x0d, 3, 4, 0x0b, 0x14];
/// First choice record kind: `6`–`9` carry `2`–`5` option labels, one `+0x14`
/// pointer per consecutive record (measured run `0x0881d8`–`0x088208`: three
/// kind-7 records, one label each; kind 7 reads `+0x14`/`+0x2c`/`+0x44` from
/// RVA `0x387de`).
pub const KIND_CHOICE_FIRST: u32 = 6;
/// Last choice record kind.
pub const KIND_CHOICE_LAST: u32 = 9;
/// Record kind at `+0x00`: the page boundary (`cmp …,0x16` at RVA `0x38f6f`).
pub const KIND_PAGE_BREAK: u32 = 0x16;

/// The effect arm's record kind (`0x36fae`): writes the effect object `0xc4bebac`
/// using the `0x47c290` / `0x47c288` tables and `+0x04`/`+0x08`/`+0x0c` words.
pub const KIND_EFFECT: u32 = 0x11;

/// One arm of the story body's per-record kind switch (`0x36bd0`–`0x39130`).
///
/// The arm is the branch target the `cmp` on the record's `+0x00` word reaches;
/// a record whose kind the page rebuild does not admit fails by name with this
/// RVA (`docs/native-api/pasture.md` §16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindArm {
    /// Record kind, the `+0x00` word.
    pub kind: u32,
    /// Branch target of the arm, an RVA inside the story body.
    pub arm_rva: u32,
    /// What the arm writes, in the measured words: the script-object word it
    /// stores or the helper it calls. No arm binds a picture.
    pub effect: &'static str,
}

/// Every record kind with a case arm inside the story body `0x36bd0`–`0x39130`,
/// ordered by kind.
///
/// Kinds [`KIND_TEXT`] and [`KIND_PAGE_BREAK`] have no arm here: the line loop
/// `0x38d40`–`0x38ff7` consumes them. The census of the 263 page keys of
/// [`crate::schedule::ROWS`] walks 4041 records and counts kinds `0x00` 2259,
/// `0x01` 973, `0x02` 293, `0x03` 5, `0x04` 13, `0x05` 87, `0x0a` 23, `0x0b`
/// 1, `0x0c` 35, `0x0d` 1, `0x0e` 9, `0x0f` 3, `0x11` 22, `0x12` 3, `0x13` 39,
/// `0x14` 12 and `0x16` 263 (`docs/native-api/pasture.md` §16). The pages the
/// intro/prologue walk plays carry kinds `0x00`/`0x01`/`0x06..=0x09`/`0x0a`/
/// `0x0c`/`0x10`/`0x16` only. Kinds `0x12`/`0x13` have no arm in this body;
/// they are consumed elsewhere.
pub const KIND_ARMS: &[KindArm] = &[
    KindArm {
        kind: KIND_SPEAKER,
        arm_rva: 0x36ce8,
        effect: "stores +0x10 into obj+0x10 and advances (0x436ced)",
    },
    KindArm {
        kind: 2,
        arm_rva: 0x36be2,
        effect: "stores +0x04 into obj+0x30 and +0x08 into obj+0x34, rewriting the \
                 argument by ±0x64 through the patient table 0xc4bc580 on seven pages \
                 (0x436be2)",
    },
    KindArm {
        kind: 3,
        arm_rva: 0x36c9d,
        effect: "stores +0x04/+0x08 into obj+0x30/+0x34, resets the voice object \
                 obj+0x1c8 and sets script state 8 (0x436c9d)",
    },
    KindArm {
        kind: 4,
        arm_rva: 0x36ccc,
        effect: "sets script state 0x0e and obj+0x1e8 = 0xff (0x436ccc)",
    },
    KindArm {
        kind: 5,
        arm_rva: 0x38d1b,
        effect: "calls the transition body 0x416210 (a 0x431120 page load and an se) \
                 and advances (0x438d1b)",
    },
    KindArm {
        kind: 6,
        arm_rva: 0x37694,
        effect: "stores the group's +0x14 label into obj+0x18 and runs the two-row hit \
                 loop, storing the 1-based hover at obj+0x8c (0x437694)",
    },
    KindArm {
        kind: 7,
        arm_rva: 0x387de,
        effect: "stores the group's +0x14/+0x2c/+0x44 labels into obj+0x18..0x20 and runs \
                 the hit loop (0x4387de)",
    },
    KindArm {
        kind: 8,
        arm_rva: 0x3906b,
        effect: "stores the group's +0x14/+0x2c/+0x44/+0x5c labels into obj+0x18..0x24 \
                 (0x43906b)",
    },
    KindArm {
        kind: 9,
        arm_rva: 0x38c31,
        effect: "stores the group's labels and runs the five-row hit loop (0x438c31)",
    },
    KindArm {
        kind: 0x0a,
        arm_rva: 0x36d0d,
        effect: "sets script state 0x0a, clears obj+0x94/0x30/0x34 and resets the voice \
                 object obj+0xb0; the page-special arms index the patient table 0xc4bc580 \
                 and 0x47c2f4 (0x436d0d)",
    },
    KindArm {
        kind: 0x0b,
        arm_rva: 0x36e7a,
        effect: "sets script state 0x0b, resets the voice object and plays the +0x04 word \
                 as an se (0x436e7a)",
    },
    KindArm {
        kind: 0x0c,
        arm_rva: 0x36f99,
        effect: "sets script state 0x0c and clears obj+0x94 (0x436f99)",
    },
    KindArm {
        kind: 0x0d,
        arm_rva: 0x37620,
        effect: "sets script state 0x0d, stores +0x04 into obj+0xa8, anchors the sound \
                 object at (40, 180) and plays the word as an se (0x437620)",
    },
    KindArm {
        kind: 0x0e,
        arm_rva: 0x390cd,
        effect: "sets script state 2 (0x4390cd)",
    },
    KindArm {
        kind: 0x0f,
        arm_rva: 0x390db,
        effect: "sets script state 4 (0x4390db)",
    },
    KindArm {
        kind: 0x10,
        arm_rva: 0x390e9,
        effect: "sets script state 6 (0x4390e9)",
    },
    KindArm {
        kind: KIND_EFFECT,
        arm_rva: 0x36fae,
        effect: "writes the effect object 0xc4bebac: obj+0x14c from the 0x47c290 table, \
                 obj+0xd4 from 0x47c288 and the +0x04/+0x08/+0x0c words into \
                 obj+0xd0/0xdc/0xe0/0xf0 (0x436fae)",
    },
    KindArm {
        kind: 0x14,
        arm_rva: 0x36cfe,
        effect: "sets script state 4 (0x436cfe)",
    },
];

/// The arm that consumes `kind`, if the story body carries one.
pub fn kind_arm(kind: u32) -> Option<&'static KindArm> {
    KIND_ARMS.iter().find(|arm| arm.kind == kind)
}

/// Records one page may carry before the boundary is declared missing. The
/// reference's first page holds five; the limit keeps a corrupt stream from
/// scanning the whole image.
pub const PAGE_RECORD_LIMIT: usize = 64;

/// The silent voice sentinel at `+0x0c` (`cmp ebx,-0x65` at RVA `0x438da9`).
/// Any word `<= 0` is silent as well.
pub const VOICE_SENTINEL: i32 = -101;

/// One step of a rebuilt script page: one record of the `.data` stream, or one
/// choice group of 2–5 consecutive records.
///
/// A step keeps kind, voice, argument, speaker pointer and treated-pointer id
/// only — the page holds no text, exactly like the runs it points into. The
/// record address stays derivable from the page base and the step widths, so a
/// step the port cannot run still travels with its RVA.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageStep {
    /// Kind 1: a speaker record. `name_va` is the `+0x10` name pointer; `0`
    /// is the measured null pointer (record `0x088c88`).
    Speaker {
        /// Speaker name pointer (a `.rdata`/`.trstr` UTF-16 run), or `0`.
        name_va: u32,
    },
    /// Kind 0: a text line. `segment` is the id rebuilt from the `+0x14`
    /// pointer (`value - image base`); `voice` is the `+0x0c` word (`<= 0`
    /// silent).
    TextLine {
        /// Text id the line draws.
        segment: u32,
        /// Voice word; `<= 0` (including [`VOICE_SENTINEL`]) plays nothing.
        voice: i32,
    },
    /// Command record (`2`/`3`/`4`/`0x0b`/`0x0c`/`0x0d`/`0x11`/`0x14`):
    /// `arg` is the `+0x04` word passed to the `0x36bd0` state machine.
    Command {
        /// Record kind that carries the command.
        kind: u32,
        /// The `+0x04` argument word.
        arg: u32,
    },
    /// Kinds 6–9: a choice of 2–5 options. Each option's label pointer is the
    /// `+0x14` word of one record of the group, so `labels.len()` is also the
    /// number of records the step consumed.
    Choice {
        /// Record kind of the group (6/7/8/9 = 2/3/4/5 options).
        kind: u32,
        /// `+0x14` label pointers, in option order.
        labels: Vec<u32>,
    },
    /// Marker record consumed by `0x36bd0` (`0x0a` / `0x10`, [`KIND_MARKERS`]).
    Marker {
        /// Record kind (`0x0a` or `0x10`).
        kind: u32,
    },
    /// Kind `0x16`: the page boundary that ends a page.
    PageBoundary,
}

impl PageStep {
    /// The `+0x00` kind word of the record the step came from (a choice group
    /// reports its group kind, so a census counts one group once).
    pub const fn kind(&self) -> u32 {
        match self {
            Self::Speaker { .. } => KIND_SPEAKER,
            Self::TextLine { .. } => KIND_TEXT,
            Self::Command { kind, .. } => *kind,
            Self::Choice { kind, .. } => *kind,
            Self::Marker { kind } => *kind,
            Self::PageBoundary => KIND_PAGE_BREAK,
        }
    }
}

/// The line a scripted page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptLine {
    /// Pool segment id of the line.
    pub segment: u32,
    /// Voice word (`<= 0` silent).
    pub voice: i32,
}

/// The records of one `.data` script page, rebuilt at run time from the user's
/// own `game.exe` bytes.
///
/// The rebuild reads 24-byte records from `base_rva` until the page boundary:
/// the admitted kinds are [`KIND_TEXT`], [`KIND_SPEAKER`], [`KIND_COMMANDS`],
/// [`KIND_CHOICE_FIRST`]–[`KIND_CHOICE_LAST`] and [`KIND_PAGE_BREAK`], every
/// text/name/label pointer must address a stored UTF-16 run, and the boundary
/// must appear within [`PAGE_RECORD_LIMIT`] records. The record behind the
/// boundary is not part of the page: it is only the next page-base candidate
/// of the stream, exactly as the native loader takes its base from the
/// scheduler (`[obj+0x0c]`), not from the boundary's successor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptPage {
    base_rva: u32,
    base_va: u32,
    steps: Vec<PageStep>,
    /// Raw `[+0x04, +0x08, +0x0c]` words parallel to `steps`, retained so
    /// command/effect arms (`0x36bd0`) read exact operands without altering [`PageStep`].
    step_args: Vec<[u32; 3]>,
}

impl ScriptPage {
    /// Rebuild the page at `base_rva` from the executable's `.data` records.
    ///
    /// A record outside the image, an unknown kind, a pointer outside the
    /// readable text sections (a runtime buffer), a text run with a unit the
    /// pool repertoire rejects and a boundary that never comes all fail by
    /// name with the record RVA.
    pub fn rebuild(exe_bytes: &[u8], base_rva: u32) -> Result<Self> {
        let image = PeImage::parse(exe_bytes)?;
        let image_base = image.image_base();
        let mut steps = Vec::new();
        let mut step_args = Vec::new();
        let mut rva = base_rva;
        let mut records = 0usize;
        loop {
            if records >= PAGE_RECORD_LIMIT {
                bail!(
                    "script page at {base_rva:#010x} has no page boundary (kind \
                     {KIND_PAGE_BREAK:#x}) within {PAGE_RECORD_LIMIT} records: the stream around \
                     {rva:#010x} is not the implemented archive's page shape"
                );
            }
            let read = |offset: u32| {
                image.read_u32(exe_bytes, rva + offset).with_context(|| {
                    format!("script record {rva:#010x} lies outside the executable image")
                })
            };
            let kind = read(0x00)?;
            let arg = read(0x04)?;
            let arg2 = read(0x08)?;
            let voice = read(0x0c)? as i32;
            let name = read(0x10)?;
            let text = read(0x14)?;
            let raw_args = [arg, arg2, voice as u32];
            match kind {
                KIND_TEXT => {
                    let segment = text.checked_sub(image_base).with_context(|| {
                        format!(
                            "script record {rva:#010x} text pointer {text:#010x} is below the \
                             image base {image_base:#010x}; ids are VA - image base"
                        )
                    })?;
                    check_text_run(&image, exe_bytes, text).with_context(|| {
                        format!("script record {rva:#010x} text pointer {text:#010x}")
                    })?;
                    steps.push(PageStep::TextLine { segment, voice });
                    step_args.push(raw_args);
                    records += 1;
                }
                KIND_SPEAKER => {
                    // A null name pointer is measured data (record 0x088c88),
                    // not a missing pointer: the record carries no name.
                    if name != 0 {
                        check_text_run(&image, exe_bytes, name).with_context(|| {
                            format!("script record {rva:#010x} speaker pointer {name:#010x}")
                        })?;
                    }
                    steps.push(PageStep::Speaker { name_va: name });
                    step_args.push(raw_args);
                    records += 1;
                }
                kind if KIND_COMMANDS.contains(&kind) || kind == KIND_EFFECT => {
                    steps.push(PageStep::Command { kind, arg });
                    step_args.push(raw_args);
                    records += 1;
                }
                kind if KIND_MARKERS.contains(&kind) => {
                    steps.push(PageStep::Marker { kind });
                    step_args.push(raw_args);
                    records += 1;
                }
                kind if (KIND_CHOICE_FIRST..=KIND_CHOICE_LAST).contains(&kind) => {
                    let count = usize::try_from(kind - KIND_CHOICE_FIRST + 2)
                        .context("choice option count")?;
                    let mut labels = Vec::with_capacity(count);
                    for option in 0..count {
                        let label_rva = rva + option as u32 * SCRIPT_RECORD_BYTES as u32;
                        let label = image.read_u32(exe_bytes, label_rva + 0x14).with_context(
                            || {
                                format!(
                                    "script record {label_rva:#010x} of the choice group at \
                                     {rva:#010x} lies outside the executable image"
                                )
                            },
                        )?;
                        check_text_run(&image, exe_bytes, label).with_context(|| {
                            format!(
                                "script record {label_rva:#010x} choice label pointer {label:#010x}"
                            )
                        })?;
                        labels.push(label);
                    }
                    steps.push(PageStep::Choice { kind, labels });
                    step_args.push(raw_args);
                    records += count;
                    rva += count as u32 * SCRIPT_RECORD_BYTES as u32;
                    continue;
                }
                KIND_PAGE_BREAK => {
                    steps.push(PageStep::PageBoundary);
                    step_args.push(raw_args);
                    return Ok(Self {
                        base_rva,
                        base_va: image_base.checked_add(base_rva).with_context(|| {
                            format!("page base {base_rva:#010x} overflows the image base {image_base:#010x}")
                        })?,
                        steps,
                        step_args,
                    });
                }
                other => {
                    // A kind outside the admitted set fails by name. When the
                    // story body carries an arm for it, the failure also names
                    // that arm, so a record family the port has not reproduced
                    // reports where the native consumes it (§16).
                    let arm = match kind_arm(other) {
                        Some(arm) => format!(
                            "its story-body arm at {:#x} {}",
                            arm.arm_rva, arm.effect
                        ),
                        None => "no arm of the story body 0x36bd0 dispatches it".to_owned(),
                    };
                    bail!(
                        "script record {rva:#010x} carries kind {other:#x}: {arm}; the page \
                         rebuild admits only {KIND_TEXT} (text line), {KIND_SPEAKER} (speaker), \
                         {KIND_COMMANDS:#x?} (commands), {KIND_EFFECT:#x} (effect), \
                         {KIND_MARKERS:#x?} (markers), {KIND_CHOICE_FIRST}..={KIND_CHOICE_LAST} \
                         (choices) and {KIND_PAGE_BREAK:#x} (page boundary)"
                    )
                }
            }
            rva += SCRIPT_RECORD_BYTES as u32;
        }
    }

    /// Record address the page was rebuilt from (an RVA).
    pub const fn base_rva(&self) -> u32 {
        self.base_rva
    }

    /// The page base VA: the scheduler dispatch word `[obj+0x0c]` and the key
    /// of [`crate::schedule::ROWS`].
    pub const fn base_va(&self) -> u32 {
        self.base_va
    }

    /// Steps in table order, from the base through the page boundary.
    pub fn steps(&self) -> &[PageStep] {
        &self.steps
    }

    /// Raw `[+0x04, +0x08, +0x0c]` words of `step_index`.
    pub fn step_args(&self, step_index: usize) -> Option<[u32; 3]> {
        self.step_args.get(step_index).copied()
    }

    /// RVA of the record that starts `step_index` (choice steps span
    /// `labels.len()` records).
    fn record_rva(&self, step_index: usize) -> u32 {
        let mut rva = self.base_rva;
        for step in &self.steps[..step_index] {
            let width = match step {
                PageStep::Choice { labels, .. } => labels.len() as u32,
                _ => 1,
            };
            rva += width * SCRIPT_RECORD_BYTES as u32;
        }
        rva
    }

    /// The page boundary record; the rebuild always ends the page at one.
    pub fn boundary_rva(&self) -> u32 {
        self.record_rva(self.steps.len() - 1)
    }

    /// Address of the record behind the boundary: the next page-base
    /// candidate, not an operand of the page scheduler.
    pub fn next_base_rva(&self) -> u32 {
        self.boundary_rva() + SCRIPT_RECORD_BYTES as u32
    }

    /// Index of the first text-line step, if the page presents one.
    pub fn first_line(&self) -> Option<usize> {
        self.steps
            .iter()
            .position(|step| matches!(step, PageStep::TextLine { .. }))
    }
}

/// The sections that carry stored text runs; the pool scan of [`crate::text`]
/// reads the same pair (`docs/native-api/pasture.md` §8).
const TEXT_SECTIONS: [&str; 2] = [".rdata", ".trstr"];

/// Read one NUL-terminated UTF-16LE run at pointer `va` and return its text.
///
/// The native code dereferences text, speaker and label words as strings with
/// no further table, so the pointer must be readable UTF-16 and nothing else:
/// a word outside `.rdata`/`.trstr` (such as a `.data` runtime buffer) is a
/// runtime pointer, not stored text, and fails by name. The one-unit runs are
/// admitted: the measured line `0x452464` and name `0x452424` are single units,
/// below the pool's two-unit admission, so the presentation reads them in place
/// instead of through the pool.
fn read_run(image: &PeImage, exe_bytes: &[u8], va: u32) -> Result<String> {
    let image_base = image.image_base();
    let rva = va.checked_sub(image_base).with_context(|| {
        format!("text pointer {va:#010x} is below the image base {image_base:#010x}")
    })?;
    for section in TEXT_SECTIONS {
        let (base, data) = image.section_data(exe_bytes, section)?;
        if rva < base {
            continue;
        }
        let offset = (rva - base) as usize;
        if offset >= data.len() {
            continue;
        }
        ensure!(
            offset % 2 == 0,
            "text pointer {va:#010x} is not two-byte aligned inside {section}"
        );
        let mut at = offset;
        let mut text = String::new();
        while at + 2 <= data.len() {
            let unit = u16::from_le_bytes([data[at], data[at + 1]]);
            if unit == 0 {
                ensure!(
                    !text.is_empty(),
                    "text pointer {va:#010x} points at an empty run inside {section}: a line, \
                     name or label carries at least one unit"
                );
                return Ok(text);
            }
            ensure!(
                crate::text::is_text_unit(unit),
                "text pointer {va:#010x} carries unit {unit:#06x}, which is outside the pool's \
                 text repertoire"
            );
            text.push(char::from_u32(u32::from(unit)).with_context(|| {
                format!("text pointer {va:#010x} carries the non-scalar unit {unit:#06x}")
            })?);
            at += 2;
        }
        bail!("text pointer {va:#010x} has no NUL terminator inside {section}");
    }
    bail!(
        "text pointer {va:#010x} lies in no readable `.rdata`/`.trstr` run: it is a runtime \
         buffer address, not stored text"
    )
}

/// Check that `va` addresses one stored UTF-16 run (see [`read_run`]).
fn check_text_run(image: &PeImage, exe_bytes: &[u8], va: u32) -> Result<()> {
    read_run(image, exe_bytes, va).map(|_| ())
}

/// Read the stored text run at pointer `va` (a `.rdata`/`.trstr` UTF-16 run).
///
/// This is the presentation-side entry for a speaker name and for a line whose
/// id is outside the rebuilt pool: the measured name `0x452424` and line
/// `0x452464` are single units below the pool's two-unit admission, and the
/// native draw body reads their pointers in place.
pub fn read_text_run(exe_bytes: &[u8], va: u32) -> Result<String> {
    let image = PeImage::parse(exe_bytes)?;
    read_run(&image, exe_bytes, va)
}

/// Read the stored text run addressed by a text id (pointer VA minus the image
/// base), for a line step whose id is not in the rebuilt pool.
pub fn read_text_by_id(exe_bytes: &[u8], segment: u32) -> Result<String> {
    let image = PeImage::parse(exe_bytes)?;
    let va = image.image_base().checked_add(segment).with_context(|| {
        format!(
            "text id {segment:#010x} overflows the image base {:#010x}",
            image.image_base()
        )
    })?;
    read_run(&image, exe_bytes, va)
}

/// One measured overlay anchor of a page-scheduler row (design 08.18 §1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    /// Anchor x (`0xc4bdfe4` = 440.0, `0xc4be030` = 1207.0).
    pub x: f32,
    /// Anchor y (`0xc4bdfe8` = 510.0, `0xc4be034` = 299.0).
    pub y: f32,
    /// Scale (`0xc4bdff4`/`0xc4be03c` = 1.0).
    pub scale: f32,
}

/// The screen-control words the effect accessors decode (probe §11).
pub mod word {
    /// The transition word (`0xC4BDF6C`; measured `1`…`0x12`).
    pub const TRANSITION: u32 = 0xc4bdf6c;
    /// The game screen-state word (`0xC4BDF5C`; measured `0`…`0x13`).
    pub const SCREEN_STATE: u32 = 0xc4bdf5c;
    /// The command-bar hover word (`0xC4BDF88`; every measured row stores 0).
    pub const BAR_HOVER: u32 = 0xc4bdf88;
    /// The command-bar campaign gate word (`0xC4BDF78`; `1` when campaign bar active).
    pub const BAR_GATE: u32 = 0xc4bdf78;
    /// The script-state word (`0xC4BDF58`; zeroed at scheduler entry, `1` by
    /// the `0x431120` loader, `2`/`4`/`5` by the measured rows that end the
    /// dialogue body's arm).
    pub const SCRIPT_STATE: u32 = 0xc4bdf58;
}

/// The two measured overlay quads: `(x, y, scale)` words.
const OVERLAY_QUADS: [(u32, u32, u32); 2] = [
    (0xc4bdfe4, 0xc4bdfe8, 0xc4bdff4),
    (0xc4be030, 0xc4be034, 0xc4be03c),
];

/// The recorded writes of one page-boundary dispatch: the matched rows of both
/// scheduler phases (`schedule::ROWS`) and the resolved operations emitted for
/// the live game state, in native order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageEffect {
    /// The dispatch key (page base VA, `[obj+0x0c]`).
    pub page_rva: u32,
    rows: [Option<&'static schedule::Row>; 2],
    trace: schedule::EvalTrace,
}

impl PageEffect {
    /// The matched rows, phase 1 first.
    pub fn rows(&self) -> impl Iterator<Item = &'static schedule::Row> + '_ {
        self.rows.iter().flatten().copied()
    }

    /// Every static operation tree of the matched rows, in native order.
    pub fn ops(&self) -> impl Iterator<Item = &'static schedule::Op> + '_ {
        self.rows().flat_map(|row| row.ops.iter())
    }

    /// Every concrete operation executed along the taken branch for the dispatch state.
    pub fn resolved_ops(&self) -> &[schedule::ResolvedOp] {
        self.trace.as_slice()
    }

    /// The `se`/`bgm` load sites the rows fire, in native order.
    pub fn se_sites(&self) -> impl Iterator<Item = u32> + '_ {
        self.trace.as_slice().iter().filter_map(|op| match op {
            schedule::ResolvedOp::Se { site } => Some(*site),
            _ => None,
        })
    }

    /// The page the row loads through `0x431120`, if any (a raw VA).
    pub fn load_page(&self) -> Option<u32> {
        self.trace.as_slice().iter().find_map(|op| match op {
            schedule::ResolvedOp::Load { page, .. } => Some(*page),
            _ => None,
        })
    }

    /// The last value written to `addr` along the executed path, if any.
    fn last_store(&self, addr: u32) -> Option<u32> {
        self.trace
            .as_slice()
            .iter()
            .filter_map(|op| match *op {
                schedule::ResolvedOp::Store { addr: a, value, .. } if a == addr => Some(value),
                schedule::ResolvedOp::QuadStore { addr: base, words, .. }
                    if addr >= base && addr < base + 16 && (addr - base) % 4 == 0 =>
                {
                    Some(words[((addr - base) / 4) as usize])
                }
                _ => None,
            })
            .last()
    }

    /// The transition word the rows leave (`0xC4BDF6C`).
    pub fn transition(&self) -> Option<u32> {
        self.last_store(word::TRANSITION)
    }

    /// The game screen-state word the rows leave (`0xC4BDF5C`).
    pub fn screen_state(&self) -> Option<u32> {
        self.last_store(word::SCREEN_STATE)
    }

    /// The command-bar hover word the rows leave (`0xC4BDF88`).
    pub fn bar_hover(&self) -> Option<u32> {
        self.last_store(word::BAR_HOVER)
    }

    /// The command-bar gate word the rows leave (`0xC4BDF78`), if explicitly stored.
    pub fn bar_gate(&self) -> Option<u32> {
        self.last_store(word::BAR_GATE)
    }

    /// The script-state word the rows explicitly write (`0xC4BDF58`), if any.
    pub fn script_state(&self) -> Option<u32> {
        self.last_store(word::SCRIPT_STATE)
    }

    /// Effective script-state word left by the dispatch (`0xC4BDF58`):
    /// explicit `0xC4BDF58` store if present, else `1` on `Op::Load`, else `0`.
    pub fn resolved_script_state(&self) -> u32 {
        self.last_store(word::SCRIPT_STATE)
            .unwrap_or_else(|| u32::from(self.load_page().is_some()))
    }

    /// The overlay anchor the rows leave, decoded from the measured quads.
    pub fn overlay(&self) -> Option<Overlay> {
        for (x, y, scale) in OVERLAY_QUADS {
            if let (Some(x), Some(y)) = (self.last_store(x), self.last_store(y)) {
                let scale = self.last_store(scale).unwrap_or(0x3f80_0000);
                return Some(Overlay {
                    x: f32::from_bits(x),
                    y: f32::from_bits(y),
                    scale: f32::from_bits(scale),
                });
            }
        }
        None
    }
}

/// What a page-boundary dispatch does next.
///
/// The native boundary calls the scheduler with the script object only; the
/// rows it reaches either load a page through `0x431120` (the loader zeroes
/// the object's index and reveal and stores script state 1), or leave the page
/// where it is after their writes. The port closes a page whose row loads
/// nothing and records the row's effect; the native object's post-boundary
/// lifetime (`0x3b14b` dispatches the dialogue body only while the script
/// state is 0/1) is a recorded known difference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageDispatch {
    /// A row loads `base_rva`: the page continues there.
    NextPage {
        /// The page base RVA the row loads.
        base_rva: u32,
        /// The row's effect, recorded for the adapter.
        effect: PageEffect,
    },
    /// No row loads a page: the presented page closes.
    End {
        /// The row's effect, recorded for the adapter.
        effect: PageEffect,
    },
}

/// A choice group the script advance captured: the native body stores the
/// group's label pointers into `obj+0x18`…`+0x28` and waits (`0x3902e`).
///
/// The answer path is the kind-6..9 hit loop (`0x4387de` kind 7, `0x438c31`
/// kind 9): the pointer or the delivery D-pad sets the 1-based hover, and the
/// selected option runs the page's measured action. The recovered page-load
/// arms are [`CHOICE_PAGE_ARMS`]; a page outside that table (or an option whose
/// arm is a controller destination or a script-state store) fails with the
/// measured arm RVA instead of naming the whole `choice-menus` row as open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptChoice {
    /// RVA of the group's first record.
    pub record_rva: u32,
    /// The group's record kind (6..=9 = 2..=5 options).
    pub kind: u32,
    /// `+0x14` label pointers, in option order (the measured `obj+0x18`…).
    pub labels: Vec<u32>,
}

/// The scripted page on screen: the rebuilt page, the record index (the native
/// `[obj+0x3c]`) and the reveal counter (the native `[obj+0x38]`).
#[derive(Debug)]
struct ScriptCursor {
    page: ScriptPage,
    index: usize,
    /// Units revealed so far: the native body adds one per tick while it is
    /// below the line's stored length (`inc eax` at `0x38f07`).
    revealed: u32,
    /// Length of the current line's stored run in UTF-16 units, measured by
    /// walking the `+0x14` string to its NUL (`0x38eea`–`0x38f01`).
    line_len: u32,
}

/// What a confirmed line advance did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advance {
    /// No scripted page is open.
    NoPage,
    /// The line is not fully revealed: the native confirm mask is not read
    /// before the reveal completes, so an early click consumes nothing.
    Waiting,
    /// The next line is presented.
    Line(ScriptLine),
    /// A choice group was captured and waits for an answer.
    Choice,
    /// The page boundary row loaded nothing and the page closed.
    Ended,
}

/// The tutorial choice's measured answer table (page base VA `0x488100`).
///
/// The kind-7 hit loop (`0x4387de`) dispatches each option through a hard-coded
/// per-page action: option 0 at `0x438a0c` loads `0x489318` (`0x438a16`),
/// option 1 at `0x438a31` loads `0x489420` (`0x438a3b`), option 2 at
/// `0x438a5a` loads `0x488e38` (`0x438a64`).
pub const TUTORIAL_ANSWERS: [u32; 3] = [0x489318, 0x489420, 0x488e38];

/// The three measured answer arms of [`TUTORIAL_ANSWERS`], in option order.
pub const TUTORIAL_ANSWER_SITES: [u32; 3] = [0x438a0c, 0x438a31, 0x438a5a];

/// One recovered option arm that loads a script page: the page VA and the RVA
/// of the instruction that loads it (`0x431120` call site or its jump).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChoicePageArm {
    /// Page VA the arm loads.
    pub target: u32,
    /// RVA of the arm's page load.
    pub site: u32,
}

/// The page-loading option arms of the kind-7/9 action table, by page base and
/// group kind. Every other measured arm either stores a controller destination
/// or a script-state word; [`CHOICE_OTHER_ARMS`] carries those with their RVA.
///
/// The tutorial page is the chain the port plays (`0x488100`); the rest are
/// recovered from the same table (`0x4387de`/`0x438c31`) so a later scene body
/// can consume them without re-reading the binary.
pub const CHOICE_PAGE_ARMS: &[(u32, u32, &[ChoicePageArm])] = &[
    (
        0x488100,
        7,
        &[
            ChoicePageArm {
                target: TUTORIAL_ANSWERS[0],
                site: TUTORIAL_ANSWER_SITES[0],
            },
            ChoicePageArm {
                target: TUTORIAL_ANSWERS[1],
                site: TUTORIAL_ANSWER_SITES[1],
            },
            ChoicePageArm {
                target: TUTORIAL_ANSWERS[2],
                site: TUTORIAL_ANSWER_SITES[2],
            },
        ],
    ),
    (
        0x48b2b0,
        7,
        &[
            ChoicePageArm {
                target: 0x48a548,
                site: 0x43899a,
            },
            ChoicePageArm {
                target: 0x489ca8,
                site: 0x4389d9,
            },
        ],
    ),
    (
        0x493f50,
        7,
        &[
            ChoicePageArm {
                target: 0x4955a0,
                site: 0x438adc,
            },
            ChoicePageArm {
                target: 0x4955e8,
                site: 0x438b10,
            },
            ChoicePageArm {
                target: 0x494010,
                site: 0x438b1c,
            },
        ],
    ),
    (
        0x496380,
        7,
        &[
            ChoicePageArm {
                target: 0x4978b0,
                site: 0x438b42,
            },
            ChoicePageArm {
                target: 0x4977a8,
                site: 0x438b65,
            },
            ChoicePageArm {
                target: 0x497ca0,
                site: 0x438b8c,
            },
        ],
    ),
    (
        0x49f788,
        7,
        &[
            ChoicePageArm {
                target: 0x4a0e80,
                site: 0x438bd8,
            },
            ChoicePageArm {
                target: 0x49fb78,
                site: 0x438be4,
            },
            ChoicePageArm {
                target: 0x4a1768,
                site: 0x438bf0,
            },
        ],
    ),
];

/// One measured option arm the port does not execute, with the RVA and the
/// action it performs. A later scene body maps these onto its controller and
/// script-state seam; until then the answer names the arm instead of the whole
/// behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChoiceOtherArm {
    /// Page base VA.
    pub page_va: u32,
    /// Group kind.
    pub kind: u32,
    /// 0-based option.
    pub option: usize,
    /// RVA of the arm's first instruction.
    pub site: u32,
    /// What the arm does.
    pub action: &'static str,
}

/// The measured non-page option arms (`0x4387de`/`0x438c31`).
pub const CHOICE_OTHER_ARMS: &[ChoiceOtherArm] = &[
    ChoiceOtherArm {
        page_va: 0x4897b0,
        kind: 7,
        option: 0,
        site: 0x4388a9,
        action: "stores controller destination 2 / target 5 / word 1 when 0xc4bc318 >= 0x2710, else plays se 3",
    },
    ChoiceOtherArm {
        page_va: 0x4897b0,
        kind: 7,
        option: 1,
        site: 0x438909,
        action: "stores controller destination 2 / target 5 / word 2",
    },
    ChoiceOtherArm {
        page_va: 0x4897b0,
        kind: 7,
        option: 2,
        site: 0x43892f,
        action: "jumps to 0x437c48",
    },
    ChoiceOtherArm {
        page_va: 0x48ade8,
        kind: 7,
        option: 0,
        site: 0x438945,
        action: "stores controller destination 2 / target 5 / word 5",
    },
    ChoiceOtherArm {
        page_va: 0x48b2b0,
        kind: 7,
        option: 2,
        site: 0x4389f3,
        action: "jumps to 0x437f3c",
    },
    ChoiceOtherArm {
        page_va: 0x48fe70,
        kind: 7,
        option: 0,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48fe70,
        kind: 7,
        option: 1,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48fe70,
        kind: 7,
        option: 2,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48ff90,
        kind: 7,
        option: 0,
        site: 0x438a84,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48ff90,
        kind: 7,
        option: 1,
        site: 0x438a9b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48ff90,
        kind: 7,
        option: 2,
        site: 0x438aad,
        action: "jumps to 0x4381c4",
    },
    ChoiceOtherArm {
        page_va: 0x492348,
        kind: 7,
        option: 0,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x492348,
        kind: 7,
        option: 1,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x492348,
        kind: 7,
        option: 2,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x494bc8,
        kind: 7,
        option: 0,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x494bc8,
        kind: 7,
        option: 1,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x494bc8,
        kind: 7,
        option: 2,
        site: 0x438c0b,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x49d010,
        kind: 7,
        option: 0,
        site: 0x438bb1,
        action: "sets 0xc4cf38c = 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x49d010,
        kind: 7,
        option: 1,
        site: 0x438bb1,
        action: "sets 0xc4cf38c = 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x49d010,
        kind: 7,
        option: 2,
        site: 0x438bb1,
        action: "sets 0xc4cf38c = 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48f438,
        kind: 9,
        option: 0,
        site: 0x438cf9,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48f438,
        kind: 9,
        option: 1,
        site: 0x438cf9,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48f438,
        kind: 9,
        option: 2,
        site: 0x438cf9,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48f438,
        kind: 9,
        option: 3,
        site: 0x438cf9,
        action: "sets script state 0xc and stores the option word",
    },
    ChoiceOtherArm {
        page_va: 0x48f438,
        kind: 9,
        option: 4,
        site: 0x438cf9,
        action: "sets script state 0xc and stores the option word",
    },
];

/// The info pages whose kind-`0x0c` record returns to the tutorial page at
/// record index [`TUTORIAL_CHOICE_INDEX`] (`0x43bfcd`/`0x43bfdf` → `0x43cb2f`;
/// index store `0x43cb3e`).
pub const TUTORIAL_INFO_PAGES: [u32; 2] = [0x489318, 0x489420];

/// The choice hit geometry: `x` in `[287.5, 992.5]` (`0x476d94`/`0x477010`),
/// row `y = 160 + 90 i +/- 35` (`0x476c9c`/`0x476c14`/`0x476b64`).
pub const CHOICE_HIT_LEFT: f32 = 287.5;
/// Right edge of the measured hit band.
pub const CHOICE_HIT_RIGHT: f32 = 992.5;
/// First row's centre.
pub const CHOICE_ROW_FIRST: f32 = 160.0;
/// Row pitch.
pub const CHOICE_ROW_STEP: f32 = 90.0;
/// Half height of one hit band.
pub const CHOICE_HALF_HEIGHT: f32 = 35.0;

/// The hit rectangle of option `index` (0-based) for a choice group with
/// `count` options (`0x43d9ea` = 220 for 2, `0x43db90` = 160 for 3,
/// `0x43d338` = 130 for 4).
pub fn choice_rect_for(count: usize, index: usize) -> Rect {
    let first = match count {
        2 => 220.0,
        4 => 130.0,
        _ => CHOICE_ROW_FIRST,
    };
    let centre = first + CHOICE_ROW_STEP * index as f32;
    Rect {
        x: 285,
        y: (centre - CHOICE_HALF_HEIGHT) as i32,
        width: 710,
        height: (CHOICE_HALF_HEIGHT * 2.0) as u32,
    }
}

/// The hit rectangle of option `index` (0-based), as the native loop builds it.
pub fn choice_rect(index: usize) -> Rect {
    let centre = CHOICE_ROW_FIRST + CHOICE_ROW_STEP * index as f32;
    Rect {
        x: CHOICE_HIT_LEFT as i32,
        y: (centre - CHOICE_HALF_HEIGHT) as i32,
        width: (CHOICE_HIT_RIGHT - CHOICE_HIT_LEFT) as u32,
        height: (CHOICE_HALF_HEIGHT * 2.0) as u32,
    }
}

/// The recovered page-load arm for one page/kind/option.
fn choice_page_arm(page_va: u32, kind: u32, option: usize) -> Option<ChoicePageArm> {
    CHOICE_PAGE_ARMS
        .iter()
        .find(|(page, group, _)| *page == page_va && *group == kind)
        .and_then(|(_, _, arms)| arms.get(option).copied())
}

/// The measured non-page arm for one page/kind/option.
fn choice_other_arm(page_va: u32, kind: u32, option: usize) -> Option<ChoiceOtherArm> {
    CHOICE_OTHER_ARMS
        .iter()
        .find(|arm| arm.page_va == page_va && arm.kind == kind && arm.option == option)
        .copied()
}

/// Inclusive point hit test, the `comiss` pairs the hit loop uses.
fn point_in(rect: Rect, x: i32, y: i32) -> bool {
    let left = i64::from(rect.x);
    let top = i64::from(rect.y);
    let right = left + i64::from(rect.width);
    let bottom = top + i64::from(rect.height);
    let (x, y) = (i64::from(x), i64::from(y));
    x >= left && x <= right && y >= top && y <= bottom
}

/// A measured scene-flow step the story queues after a closed page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SceneStep {
    /// The start controller's event page (`0x4088f6`).
    Briefing,
    /// The rest screen's first page (`0x41745c`).
    Tutorial,
}

/// Script-object fields maintained by the `0x36bd0` / `0x43b120` record handlers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptObjState {
    /// `[obj+0x04]` sub-state word (`0`, `4`, `6`, `8`, `0xa`, `0xb`, `0xc`, `0xd`, `0xe`).
    pub sub_state: u32,
    /// `[obj+0x10]` current speaker name pointer (`0` when cleared by command arms).
    pub speaker_va: u32,
    /// `[obj+0x30]` primary command argument word.
    pub arg0: u32,
    /// `[obj+0x34]` secondary command argument word.
    pub arg1: u32,
    /// `[obj+0x94]` advance-enable flag (`1` when line walk is active).
    pub line_gate: u32,
    /// `[obj+0x98]` page-special branch selector.
    pub variant: u32,
    /// `[obj+0xa4]` background image slot passed to `0x43fa10`.
    pub bg_slot: u32,
    /// `[obj+0xa8]` primary CG / portrait slot index.
    pub cg_slot: i32,
    /// `[obj+0xac]` secondary / previous CG slot index.
    pub prev_cg_slot: i32,
    /// `[obj+0xc8]` portrait expression/pose selector (`0..=3`).
    pub pose_state: u32,
    /// `[obj+0xd0]` portrait alpha ramp (`0..=0xff`).
    pub portrait_alpha: u32,
    /// `[obj+0xd4]` resolved portrait table word (`0x47c288` / `0x47c2ac` / `0x47c2d0` / `0x47c2f4`).
    pub portrait_word: u32,
    /// `[obj+0xdc]` portrait layer word 0.
    pub portrait_x: u32,
    /// `[obj+0xe0]` portrait layer word 1.
    pub portrait_y: u32,
    /// `[obj+0xec]` transition/effect mode slot (`0`, `2`, `0xa`).
    pub effect_mode: u32,
    /// `[obj+0xf0]` effect blend word (`0`, `2`).
    pub effect_blend: u32,
    /// `[obj+0xf4]` saved portrait table word on `0x4a0778`.
    pub effect_prev: u32,
    /// `[obj+0x14c]` resolved `0x47c290` / page-special table word.
    pub table_word: u32,
    /// `[obj+0x150]` overlay slot (`5`).
    pub extra_slot: u32,
    /// `[obj+0x154]` overlay fade phase (`0..=3`).
    pub overlay_phase: u32,
    /// `[obj+0x1bc]` fade counter (kind `0x14`).
    pub fade_1bc: u32,
    /// `[obj+0x1e8]` fade counter (kind `3`/`4`).
    pub fade_1e8: u32,
}

impl ScriptObjState {
    /// Zero-initialized script-object state.
    pub const fn new() -> Self {
        Self {
            sub_state: 0,
            speaker_va: 0,
            arg0: 0,
            arg1: 0,
            line_gate: 0,
            variant: 0,
            bg_slot: 0,
            cg_slot: 0,
            prev_cg_slot: 0,
            pose_state: 0,
            portrait_alpha: 0,
            portrait_word: 0,
            portrait_x: 0,
            portrait_y: 0,
            effect_mode: 0,
            effect_blend: 0,
            effect_prev: 0,
            table_word: 0,
            extra_slot: 0,
            overlay_phase: 0,
            fade_1bc: 0,
            fade_1e8: 0,
        }
    }
}

enum StepControl {
    Advance(usize),
    JumpPage { target_va: u32, record_index: usize },
}

const KIND2_PATIENT_PAGES: [u32; 7] = [
    0x48b340, 0x489b88, 0x48b430, 0x48b988, 0x48b748, 0x48a620, 0x48a8a8,
];

fn read_rdata_u32(image: Option<&[u8]>, image_base: u32, va: u32) -> u32 {
    let Some(bytes) = image else {
        return 0;
    };
    let Some(rva) = va.checked_sub(image_base) else {
        return 0;
    };
    PeImage::parse(bytes)
        .ok()
        .and_then(|pe| pe.read_u32(bytes, rva))
        .unwrap_or(0)
}

/// The page scheduler (`0x315a0`) and the open page's cursor.
///
/// The scheduler holds the page base, the record index and the reveal counter
/// of the presentation walk, dispatches through [`schedule::ROWS`] and
/// reproduces the measured line loop and record state machine (`0x36bd0`–`0x39130`):
///
/// * one revealed unit per [`PageScheduler::tick`] (`0x38f07`), the Ctrl
///   release filling the line (`0x38f21`–`0x38f3f`);
/// * a confirm (the left press or Ctrl key-up mask at `0x38f47`) advances only
///   once the reveal is complete, consuming speaker, marker and command records
///   and dispatching at the `0x16` boundary (`0x38f6f` -> `0x315a0`);
/// * a choice group stops the advance and waits.
///
/// The port presents each line whole through the shared text service; the
/// reveal counter gates the confirm exactly as the native loop does and is
/// not a renderer (README known difference: no per-unit draw).
#[derive(Debug)]
pub struct PageScheduler {
    cursor: Option<ScriptCursor>,
    image: Option<Arc<[u8]>>,
    pending: Option<PageEffect>,
    choice: Option<ScriptChoice>,
    /// The 1-based hover the kind-6..9 hit loop stores at `obj+0x8c`
    /// (`0x38881`); 0 before the pointer enters a band.
    choice_hover: u32,
    /// The intro-run flag `0xc4bc338`: set by the new-game arm (`0x4082be`),
    /// cleared by the day start (`0x4084bc`). The transition-`0x0f` gate reads
    /// it (`0x1b909`).
    intro: bool,
    /// The live transition word `0xc4bdf6c`: the last value a boundary row
    /// stored. The gate reads it (`0x1b912`/`0x1ba3f`).
    transition: u32,
    /// A measured scene step the closed page queued.
    scene: Option<SceneStep>,
    /// Live scheduler/game state (`0xC4BDF58` and patient/global words).
    sched: schedule::SchedState,
    /// Per-record `0x36bd0` script-object state.
    script_obj: ScriptObjState,
}

/// The behaviour row a page scheduler miss reports.
fn dialogue_behaviour() -> crate::rules::Behaviour {
    crate::rules::behaviour("dialogue-sequencing")
        .expect("the behaviour inventory carries the dialogue-sequencing row")
}

impl PageScheduler {
    /// No page open, no executable bytes, no pending effect.
    pub const fn new() -> Self {
        Self {
            cursor: None,
            image: None,
            pending: None,
            choice: None,
            choice_hover: 0,
            intro: false,
            transition: 0,
            scene: None,
            sched: schedule::SchedState::new(),
            script_obj: ScriptObjState::new(),
        }
    }

    /// Live `0xC4BDF58` script state word (`0` idle / post-scheduler, `1` active page,
    /// or explicit `2`/`4`/`5` written by a boundary row).
    pub const fn script_state(&self) -> u32 {
        self.sched.script_state
    }

    /// Read-only view of the live scheduler state.
    pub const fn sched_state(&self) -> &schedule::SchedState {
        &self.sched
    }

    /// Mutable access to the live scheduler state for game-state synchronization and tests.
    pub fn sched_state_mut(&mut self) -> &mut schedule::SchedState {
        &mut self.sched
    }

    /// Read-only view of the `0x36bd0` script-object state.
    pub const fn script_obj(&self) -> &ScriptObjState {
        &self.script_obj
    }

    /// Mutable access to the `0x36bd0` script-object state (for setting `variant`, etc.).
    pub fn script_obj_mut(&mut self) -> &mut ScriptObjState {
        &mut self.script_obj
    }

    /// Resolve the rows a page boundary dispatches to against a default scheduler state.
    ///
    /// Every key present in `schedule::ROWS` (196 presentation + 67 tail) now evaluates
    /// against live state instead of failing as `Guarded` or `ComputedPage`. A key
    /// in neither table fails as an unknown page base.
    pub fn dispatch(page_rva: u32, image_base: u32, boundary_rva: u32) -> Result<PageDispatch> {
        let mut state = schedule::SchedState::new();
        Self::dispatch_with_state(page_rva, image_base, boundary_rva, &mut state, None)
    }

    /// Evaluate the matched `schedule::ROWS` entries for `page_rva` against
    /// live `state` (and optional executable bytes for `.rdata` table lookups).
    pub fn dispatch_with_state(
        page_rva: u32,
        image_base: u32,
        boundary_rva: u32,
        state: &mut schedule::SchedState,
        image: Option<&[u8]>,
    ) -> Result<PageDispatch> {
        let behaviour = dialogue_behaviour();
        let row = schedule::row(page_rva, schedule::Phase::Page);
        let tail = schedule::row(page_rva, schedule::Phase::Tail);
        if row.is_none() && tail.is_none() {
            bail!(
                "Open: behaviour `{}` at RVA {:#x} is not implemented for page base \
                 {page_rva:#010x}: the boundary record {boundary_rva:#010x} calls the page \
                 scheduler 0x315a0 with the current page base as its key ([obj+0x0c]), and \
                 neither of the two decoded spines (196 + 67 keys, schedule::ROWS) carries it",
                behaviour.name,
                behaviour.rva
            );
        }
        let trace = schedule::evaluate_rows(&[row, tail], state, image);
        let effect = PageEffect {
            page_rva,
            rows: [row, tail],
            trace,
        };
        match effect.load_page() {
            Some(page_va) => {
                let base_rva = page_va.checked_sub(image_base).with_context(|| {
                    format!(
                        "page scheduler row {page_rva:#010x} loads {page_va:#010x}, below the \
                         image base {image_base:#010x}"
                    )
                })?;
                Ok(PageDispatch::NextPage { base_rva, effect })
            }
            None => Ok(PageDispatch::End { effect }),
        }
    }

    /// Point the cursor at the page's text line (`0x38eea`-`0x38f07`).
    fn begin_line(&mut self) -> Result<()> {
        let Some(cursor) = self.cursor.as_mut() else {
            return Ok(());
        };
        let Some(PageStep::TextLine { segment, .. }) = cursor.page.steps().get(cursor.index)
        else {
            bail!(
                "script page at {:#010x} index {} is not a text line: the cursor starts only on \
                 one",
                cursor.page.base_rva(),
                cursor.index
            );
        };
        let segment = *segment;
        let image = self
            .image
            .clone()
            .context("the page scheduler has no executable bytes: a page opens from the user's game.exe .data")?;
        let text = read_text_by_id(&image, segment)
            .with_context(|| format!("reveal length of line {segment:#010x}"))?;
        let len = u32::try_from(text.chars().count()).context("line length exceeds u32")?;
        let cursor = self.cursor.as_mut().expect("checked above");
        cursor.revealed = 0;
        cursor.line_len = len;
        Ok(())
    }

    /// Present `page` rebuilt from `image` (the user's own executable bytes):
    /// the cursor starts at record 0 (the native loader zeroes `+0x3c` and sets
    /// `0xC4BDF58 = 1` at `0x431128`).
    pub fn open(&mut self, image: Arc<[u8]>, page: ScriptPage) -> Result<()> {
        self.cursor = Some(ScriptCursor {
            page,
            index: 0,
            revealed: 0,
            line_len: 0,
        });
        self.image = Some(image);
        self.pending = None;
        self.choice = None;
        self.choice_hover = 0;
        self.intro = false;
        self.transition = 0;
        self.scene = None;
        self.script_obj = ScriptObjState::new();
        self.sched.script_state = 1;
        let _ = self.advance_or_dispatch(false)?;
        Ok(())
    }

    /// Present the page the new-game arm loads (`0x4082b4`) and set the
    /// intro-run flag it stores right after (`0x4082be`, `0xc4bc338 = 1`).
    ///
    /// The flag is what makes the prologue body's transition-`0x0f` gate fire
    /// (`0x1b909`); the day-start arm clears it (`0x4084bc`).
    pub fn open_intro(&mut self, image: Arc<[u8]>, page: ScriptPage) -> Result<()> {
        self.open(image, page)?;
        self.intro = true;
        Ok(())
    }

    /// Run the scene step a closed page queued.
    ///
    /// Both steps are measured loaders: the start controller's destination-4
    /// phase-1 arm (`0x4088f6`, page `0x488340`) and the rest screen's first
    /// page (`0x41745c`, page `0x488100`). The step that enters the rest
    /// screen clears the intro flag the way the day-start arm does (`0x4084bc`).
    pub fn advance_scene(&mut self) -> Result<Option<Advance>> {
        let Some(step) = self.scene.take() else {
            return Ok(None);
        };
        let image = self
            .image
            .clone()
            .context("the page scheduler has no executable bytes: a scene opens from the user's game.exe .data")?;
        let (base_rva, leaves_intro) = match step {
            SceneStep::Briefing => (PROLOGUE_BRIEFING_RVA, false),
            SceneStep::Tutorial => (TUTORIAL_PAGE_RVA, true),
        };
        let page = ScriptPage::rebuild(&image, base_rva).with_context(|| {
            format!("scene step {step:?} rebuilds page {base_rva:#010x}")
        })?;
        self.cursor = Some(ScriptCursor {
            page,
            index: 0,
            revealed: 0,
            line_len: 0,
        });
        self.choice = None;
        self.choice_hover = 0;
        self.transition = 0;
        self.script_obj = ScriptObjState::new();
        self.sched.script_state = 1;
        if leaves_intro {
            self.intro = false;
        }
        Ok(Some(self.advance_or_dispatch(false)?))
    }

    fn read_rdata_word(&self, image_base: u32, va: u32) -> u32 {
        read_rdata_u32(self.image.as_deref(), image_base, va)
    }

    fn active_patient_tag_word(&self) -> i32 {
        self.sched.read_global(
            0x0c4bc_580u32.wrapping_add(self.sched.active_patient.wrapping_mul(0xa0)),
        ) as i32
    }

    fn sync_cg_lookup(&mut self, image_base: u32) {
        if let Ok(cg) = u32::try_from(self.script_obj.cg_slot) {
            let entry_idx = self.script_obj.pose_state.saturating_add(cg.saturating_mul(4));
            let va = 0x47c290u32.wrapping_add(entry_idx.saturating_mul(36));
            self.script_obj.table_word = self.read_rdata_word(image_base, va);
        }
    }

    fn unlock_cg_if_valid(&mut self, id: i32) {
        if let Ok(cg) = u32::try_from(id) {
            self.sched.unlock_cg(cg);
        }
    }

    /// Execute one command or marker record via the `0x36bd0` / `0x43b120` state machine.
    fn execute_record_step(
        &mut self,
        base_va: u32,
        image_base: u32,
        step_index: usize,
        kind: u32,
        args: [u32; 3],
        steps: &[PageStep],
        step_args: &[[u32; 3]],
    ) -> Result<StepControl> {
        let [arg, arg2, arg3] = args;
        match kind {
            2 => {
                // `0x436be2`: write obj+0x30/0x34, resolve +-0x64 on 7 pages from active patient.
                let signed_arg = arg as i32;
                let resolved = if KIND2_PATIENT_PAGES.contains(&base_va)
                    && (signed_arg == 0x64 || signed_arg == -0x64)
                {
                    let w = self.active_patient_tag_word();
                    if signed_arg == 0x64 {
                        w as u32
                    } else {
                        w.wrapping_neg() as u32
                    }
                } else {
                    arg
                };
                self.script_obj.arg0 = resolved;
                self.script_obj.arg1 = arg2;
                if self.script_obj.cg_slot > 0 {
                    self.script_obj.cg_slot = 0;
                }
                Ok(StepControl::Advance(1))
            }
            3 => {
                // `0x436c9d` -> `0x43be8d`: set sub_state 8 -> complete ramp (`0x1e8 = 0xff`), return 0.
                self.script_obj.arg0 = arg;
                self.script_obj.arg1 = arg2;
                self.script_obj.fade_1e8 = 0xff;
                self.script_obj.sub_state = 0;
                Ok(StepControl::Advance(1))
            }
            4 => {
                // `0x436ccc` -> `0x43cc07`: fade ramp on obj+0x1e8 -> per-page completion.
                self.script_obj.fade_1e8 = 0;
                self.script_obj.arg0 = 0;
                match base_va {
                    0x48e7a8 => {
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg1 = 0;
                        self.script_obj.cg_slot = 0x26;
                        let pose = self.script_obj.pose_state;
                        self.script_obj.table_word = self.read_rdata_word(
                            image_base,
                            0x47d7f0u32.wrapping_add(pose.wrapping_mul(36)),
                        );
                        self.unlock_cg_if_valid(0x26);
                        Ok(StepControl::Advance(1))
                    }
                    0x4978b0 => {
                        let skill2 = self.sched.read_global(0x0c4bc_35c);
                        let target_va = if skill2 == 1 { 0x4975f8 } else { 0x4987e0 };
                        Ok(StepControl::JumpPage {
                            target_va,
                            record_index: 0,
                        })
                    }
                    0x49f038 => Ok(StepControl::JumpPage {
                        target_va: 0x4a0328,
                        record_index: 0,
                    }),
                    _ => {
                        self.script_obj.sub_state = 0;
                        self.script_obj.line_gate = 1;
                        Ok(StepControl::Advance(1))
                    }
                }
            }
            0x0a => {
                // `0x436d0d` -> `0x43ccf4`: resolve portrait CG slot, lookup 0x47c290, unlock CG.
                self.script_obj.arg0 = 0;
                self.script_obj.arg1 = 0;
                match base_va {
                    0x48aea8 if arg == 0x64 => {
                        let w = self.active_patient_tag_word();
                        if (0x15..0x1e).contains(&w) {
                            self.script_obj.cg_slot = w + 0xaa;
                        }
                    }
                    0x48a6f8 if arg == 0x64 => {
                        self.script_obj.cg_slot = self.active_patient_tag_word() + 0xb4;
                    }
                    0x489ca8 if arg == 0x64 => {
                        let c = self.active_patient_tag_word() + 0xa0;
                        self.script_obj.cg_slot = c;
                        self.script_obj.pose_state = 3;
                        if let Ok(cu) = u32::try_from(c) {
                            self.script_obj.portrait_word = self.read_rdata_word(
                                image_base,
                                0x47c2f4u32.wrapping_add(cu.saturating_mul(144)),
                            );
                        }
                        self.script_obj.portrait_x = 0;
                        self.script_obj.portrait_y = 0;
                    }
                    _ => {
                        self.script_obj.cg_slot = arg as i32;
                    }
                }
                self.sync_cg_lookup(image_base);
                if base_va != 0x487098 {
                    self.unlock_cg_if_valid(self.script_obj.cg_slot);
                }
                if base_va == 0x496ea8 && self.script_obj.cg_slot == 0x55 {
                    self.unlock_cg_if_valid(0xbd);
                }
                self.script_obj.portrait_alpha = 0xff;
                self.script_obj.sub_state = 0;
                self.script_obj.line_gate = 1;
                let keep_idle = matches!(
                    base_va,
                    0x4901d0
                        | 0x4932c0
                        | 0x494e98
                        | 0x498678
                        | 0x49b4c8
                        | 0x49d208
                        | 0x49c968
                        | 0x49d148
                        | 0x4a1270
                ) || (base_va == 0x489ca8 && (step_index + 1) <= 0x0c);
                if keep_idle {
                    self.script_obj.overlay_phase = 0;
                } else {
                    self.script_obj.overlay_phase = 1;
                    self.script_obj.extra_slot =
                        if matches!(self.script_obj.cg_slot, 0xbf | 0xc0) {
                            3
                        } else {
                            5
                        };
                }
                Ok(StepControl::Advance(1))
            }
            0x0b => {
                // `0x436e7a` -> `0x43ccf4`: store prev_cg, pose updates, unlock new CG.
                self.script_obj.arg0 = 0;
                self.script_obj.arg1 = 0;
                if matches!(base_va, 0x489318 | 0x48d680) {
                    self.script_obj.prev_cg_slot = self.script_obj.cg_slot;
                    self.script_obj.effect_mode = 0;
                    self.script_obj.effect_prev = 0;
                    self.script_obj.cg_slot = arg as i32;
                    self.script_obj.pose_state = 1;
                    self.script_obj.portrait_word = 1;
                    self.script_obj.portrait_x = 0;
                    self.script_obj.portrait_y = 0;
                } else if base_va == 0x4a0778 {
                    self.script_obj.prev_cg_slot = self.script_obj.cg_slot;
                    self.script_obj.effect_mode = 2;
                    self.script_obj.effect_prev = self.script_obj.portrait_word;
                    self.script_obj.cg_slot = arg as i32;
                    self.script_obj.pose_state = 0;
                    self.script_obj.portrait_word = 0;
                    self.script_obj.portrait_x = 0;
                    self.script_obj.portrait_y = 0;
                } else {
                    self.script_obj.cg_slot = arg as i32;
                }
                if self.script_obj.cg_slot != self.script_obj.prev_cg_slot {
                    self.unlock_cg_if_valid(self.script_obj.cg_slot);
                }
                self.script_obj.portrait_alpha = 0xff;
                self.script_obj.sub_state = 0;
                self.script_obj.line_gate = 1;
                Ok(StepControl::Advance(1))
            }
            0x0c => {
                // `0x436f99` -> `0x43bf83..0x43cb64`: clear alpha & cg_slot, then page-specials.
                self.script_obj.portrait_alpha = 0;
                self.script_obj.cg_slot = 0;
                self.script_obj.sub_state = 0;
                self.script_obj.line_gate = 1;
                let pose_table_lookup = |this: &mut Self, cg: i32, table_va: u32| {
                    this.script_obj.cg_slot = cg;
                    let word = this.read_rdata_word(
                        image_base,
                        table_va.wrapping_add(this.script_obj.pose_state.wrapping_mul(36)),
                    );
                    this.script_obj.table_word = word;
                    this.unlock_cg_if_valid(cg);
                };
                match base_va {
                    page if TUTORIAL_INFO_PAGES.contains(&page) => {
                        return Ok(StepControl::JumpPage {
                            target_va: image_base + TUTORIAL_PAGE_RVA,
                            record_index: TUTORIAL_CHOICE_INDEX,
                        });
                    }
                    0x48a6f8 => {
                        return Ok(StepControl::JumpPage {
                            target_va: 0x48ba90,
                            record_index: 0,
                        });
                    }
                    0x48fee8 => {
                        return Ok(StepControl::JumpPage {
                            target_va: 0x490d58,
                            record_index: 0,
                        });
                    }
                    0x491628 => {
                        self.sched.write_global(0x0c4cf_430, (-4i32) as u32);
                        return Ok(StepControl::JumpPage {
                            target_va: 0x491b80,
                            record_index: 0,
                        });
                    }
                    0x4951b0 => {
                        return Ok(StepControl::JumpPage {
                            target_va: 0x4952e8,
                            record_index: 0,
                        });
                    }
                    0x497658 => {
                        return Ok(StepControl::JumpPage {
                            target_va: 0x497aa8,
                            record_index: 0,
                        });
                    }
                    0x49be40 => {
                        return Ok(StepControl::JumpPage {
                            target_va: 0x49bf18,
                            record_index: 0,
                        });
                    }
                    0x49d010 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        self.script_obj.cg_slot = match self.script_obj.variant {
                            0 => 0x7c,
                            1 => 0x7e,
                            2 => 0x7f,
                            _ => 0,
                        };
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(self.script_obj.cg_slot);
                        return Ok(StepControl::JumpPage {
                            target_va: 0x49d148,
                            record_index: 0,
                        });
                    }
                    0x4a1b70 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        self.script_obj.effect_mode = 0xa;
                        pose_table_lookup(self, 0x92, 0x4814b0);
                        return Ok(StepControl::JumpPage {
                            target_va: 0x4a1930,
                            record_index: 0,
                        });
                    }
                    0x492948 | 0x4a0778 => {
                        self.script_obj.cg_slot = -4;
                    }
                    0x489ca8 if arg == 1 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        self.script_obj.cg_slot = self.active_patient_tag_word() + 0xaa;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(self.script_obj.cg_slot);
                    }
                    0x48f5d0 | 0x48d680 => {
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        if base_va == 0x48d680 && arg == 2 {
                            self.script_obj.cg_slot = 0x19;
                            self.script_obj.pose_state = 1;
                            self.script_obj.portrait_word = self.read_rdata_word(image_base, 0x47d0bc);
                            self.script_obj.portrait_x = 0;
                            self.script_obj.portrait_y = 0;
                            self.unlock_cg_if_valid(0x19);
                        } else if step_index + 1 < steps.len() {
                            let next_arg = step_args[step_index + 1][0];
                            let cg = next_arg as i32;
                            self.script_obj.cg_slot = cg;
                            if let Ok(cgu) = u32::try_from(cg) {
                                let va = 0x47c290u32.wrapping_add(cgu.saturating_mul(144));
                                self.script_obj.table_word = self.read_rdata_word(image_base, va);
                            }
                            self.unlock_cg_if_valid(cg);
                            return Ok(StepControl::Advance(2));
                        }
                    }
                    0x48ec70 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        pose_table_lookup(self, 0x1b, 0x47d1c0);
                    }
                    0x490db8 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        pose_table_lookup(self, 0x17, 0x47cf80);
                    }
                    0x48fe70 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = match self.script_obj.variant {
                            0 => 0x18,
                            1 => 0x20,
                            2 => 0x1a,
                            _ => self.script_obj.cg_slot,
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x490ad0 | 0x48ff90 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = match self.script_obj.variant {
                            0 => 0x17,
                            1 => 0x21,
                            _ => self.script_obj.cg_slot,
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x48f438 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = match self.script_obj.variant {
                            0 => 0x18,
                            1 => 0x20,
                            2 => 0x1a,
                            3 => 0x1b,
                            4 => 0x1c,
                            _ => self.script_obj.cg_slot,
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x492348 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = match self.script_obj.variant {
                            0 => 0x2c,
                            1 => 0x2e,
                            2 => 0x2f,
                            _ => self.script_obj.cg_slot,
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x492ab0 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        if arg == 1 {
                            self.script_obj.cg_slot = 0x2b;
                        } else if arg == 2 {
                            self.script_obj.cg_slot = 0x2c;
                            self.script_obj.effect_mode = 0xa;
                        }
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(self.script_obj.cg_slot);
                    }
                    0x495630 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = if (step_index + 1) < 0x0a {
                            0x3f
                        } else {
                            self.script_obj.prev_cg_slot = 0;
                            0x42
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x4933c8 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        pose_table_lookup(self, 0x40, 0x47e690);
                    }
                    0x494bc8 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = match self.script_obj.variant {
                            0 => 0x42,
                            1 => 0x43,
                            2 => 0x44,
                            _ => self.script_obj.cg_slot,
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x497ca0 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        pose_table_lookup(self, 0x53, 0x47f140);
                        self.script_obj.effect_mode = 0xa;
                    }
                    0x496ea8 if arg != 4 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = match arg {
                            1 => 0x56,
                            3 => 0x57,
                            _ => 0x58,
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x499ad0 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = 0x6a + i32::from((step_index + 1) >= 0x0f);
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x49a538 if step_index + 1 != 0x2b => {
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let cg = if step_index + 1 < 0x0f {
                            0x66
                        } else if step_index + 1 < 0x1e {
                            0x67
                        } else {
                            0x68
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x49b708 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let idx = step_index + 1;
                        let cg = if idx < 5 {
                            0x67
                        } else if idx < 0x14 {
                            0x6d
                        } else if idx <= 0x37 {
                            0x6e
                        } else {
                            0x72
                        };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    0x49c968 => {
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg1 = 0;
                        if arg == 1 {
                            self.script_obj.speaker_va = 0;
                            self.script_obj.arg0 = 0;
                            pose_table_lookup(self, 0x7c, 0x480850);
                            self.script_obj.effect_mode = 0xa;
                        } else if arg == 2 {
                            self.script_obj.arg0 = 0;
                            pose_table_lookup(self, 0x7d, 0x4808e0);
                        }
                    }
                    0x4a1270 if (step_index + 1) < 0x14 => {
                        self.script_obj.speaker_va = 0;
                        self.script_obj.sub_state = 0xa;
                        self.script_obj.line_gate = 0;
                        self.script_obj.arg0 = 0;
                        self.script_obj.arg1 = 0;
                        let idx = step_index + 1;
                        let cg = if idx < 5 { 0x93 } else { 0x94 };
                        self.script_obj.cg_slot = cg;
                        self.sync_cg_lookup(image_base);
                        self.unlock_cg_if_valid(cg);
                    }
                    _ => {}
                }
                Ok(StepControl::Advance(1))
            }
            0x0d => {
                // `0x437620` -> `0x43b228`: reveal overlay and unlock `arg`, completing with marker on 0x4891b0.
                self.script_obj.arg0 = 0;
                self.script_obj.arg1 = 0;
                self.script_obj.cg_slot = arg as i32;
                self.unlock_cg_if_valid(self.script_obj.cg_slot);
                self.script_obj.overlay_phase = 0;
                self.script_obj.portrait_alpha = 0xff;
                if matches!(base_va, 0x4891b0 | 0x48b850) {
                    self.script_obj.pose_state = 3;
                    self.script_obj.portrait_word = 1;
                    self.script_obj.portrait_x = 0;
                    self.script_obj.portrait_y = 0;
                    if base_va == 0x4891b0 {
                        self.sched.write_global(0x0c4bc_da0, 1);
                    }
                } else {
                    self.script_obj.pose_state = 1;
                }
                Ok(StepControl::Advance(1))
            }
            0x10 => {
                // `0x4390e9` -> `0x43bdf1`: sub_state 6 -> 7 -> 0, info page sets pose/portrait 1.
                if base_va == 0x489318 {
                    self.script_obj.pose_state = 1;
                    self.script_obj.portrait_word = 1;
                    self.script_obj.portrait_x = 0;
                    self.script_obj.portrait_y = 0;
                }
                self.script_obj.sub_state = 0;
                Ok(StepControl::Advance(1))
            }
            KIND_EFFECT => {
                // `0x436fae`: effect object `0xc4bebac` / pose / table updates.
                self.script_obj.arg0 = 0;
                self.script_obj.arg1 = 0;
                self.script_obj.portrait_alpha = 0xff;
                let signed_arg = arg as i32;
                if signed_arg == -1 || signed_arg == -5 {
                    self.script_obj.cg_slot = signed_arg;
                } else if arg == 0 && arg2 == 0 && arg3 == 0 {
                    if matches!(base_va, 0x486918 | 0x497ca0) {
                        self.script_obj.effect_mode = 0;
                    } else if matches!(base_va, 0x4a0778 | 0x4a1648) {
                        self.script_obj.cg_slot = -4;
                    } else {
                        self.script_obj.cg_slot = 0;
                    }
                } else if arg == 0 {
                    self.script_obj.pose_state = arg2;
                    self.script_obj.effect_mode = arg3;
                    self.sync_cg_lookup(image_base);
                    if !(base_va == 0x487488 && self.script_obj.cg_slot == 0xdf && arg2 == 1) {
                        if let Ok(cg) = u32::try_from(self.script_obj.cg_slot) {
                            let va = 0x47c288u32
                                .wrapping_add(arg2.saturating_add(cg.saturating_mul(4)).wrapping_mul(36));
                            self.script_obj.portrait_word = self.read_rdata_word(image_base, va);
                        }
                        self.script_obj.portrait_x = 0;
                        self.script_obj.portrait_y = 0;
                    }
                    let slot = self.script_obj.cg_slot;
                    if base_va == 0x48d680 && slot == 0x1f {
                        self.script_obj.effect_blend = 2;
                    } else if (base_va == 0x48d680 && slot == 0x1e)
                        || (base_va == 0x49ea50 && slot == 0x8d)
                        || matches!(
                            base_va,
                            0x4932c0 | 0x48efb8 | 0x4918c8 | 0x491268 | 0x493da0 | 0x496758 | 0x499398
                        )
                    {
                        self.script_obj.sub_state = 0;
                        self.script_obj.overlay_phase = 0;
                        self.script_obj.line_gate = 1;
                        self.script_obj.portrait_alpha = 0xff;
                    } else if base_va == 0x487488 && slot == 0xdf && arg2 == 1 {
                        self.script_obj.portrait_word =
                            self.script_obj.portrait_word.wrapping_add(0x28);
                        self.script_obj.extra_slot = 5;
                        self.script_obj.effect_blend = 0;
                        self.script_obj.pose_state = 1;
                    }
                } else {
                    self.script_obj.cg_slot = signed_arg;
                    self.script_obj.pose_state = arg2;
                    self.script_obj.effect_mode = arg3;
                    self.sync_cg_lookup(image_base);
                    if let Ok(cg) = u32::try_from(signed_arg) {
                        let va = 0x47c288u32
                            .wrapping_add(arg2.saturating_add(cg.saturating_mul(4)).wrapping_mul(36));
                        self.script_obj.portrait_word = self.read_rdata_word(image_base, va);
                        self.unlock_cg_if_valid(signed_arg);
                    }
                    self.script_obj.portrait_x = 0;
                    self.script_obj.portrait_y = 0;
                }
                if base_va == 0x492ab0
                    && self.script_obj.cg_slot == 0x2c
                    && ((self.script_obj.pose_state == 1 && self.script_obj.effect_mode == 1)
                        || (self.script_obj.pose_state == 2 && self.script_obj.effect_mode == 0))
                {
                    self.script_obj.overlay_phase = 3;
                    self.script_obj.line_gate = 0;
                }
                Ok(StepControl::Advance(1))
            }
            0x14 => {
                // `0x436cfe` -> `0x43b924..0x43bdbf`: fade/background updates.
                self.script_obj.fade_1bc = 0;
                self.script_obj.sub_state = 0;
                let load_cg = |this: &mut Self, cg: i32| {
                    this.script_obj.cg_slot = cg;
                    this.script_obj.portrait_alpha = 0xff;
                    this.sync_cg_lookup(image_base);
                };
                match base_va {
                    0x48f438 => {
                        self.sched.write_global(0x0c4bc_2e4, 2);
                        self.sched.write_global(0x0c4bc_2f0, 4);
                        self.sched.write_global(0x0c4bc_2f4, 5);
                    }
                    0x491268 => {
                        self.script_obj.portrait_alpha = 0xff;
                    }
                    0x497ca0 => {
                        self.sched.write_global(0x0c4bc_2f8, 9);
                        self.script_obj.cg_slot = -1;
                        self.script_obj.portrait_alpha = 0xff;
                        self.script_obj.speaker_va = 0;
                    }
                    0x49f038 => {
                        self.sched.write_global(0x0c4bc_31c, 3);
                        self.script_obj.arg0 = 0x11;
                    }
                    0x4a0328 => {
                        self.script_obj.bg_slot = u32::MAX;
                        self.script_obj.arg0 = 0;
                    }
                    0x4a20f8 => {
                        self.script_obj.cg_slot = -2;
                        self.script_obj.prev_cg_slot = 3;
                        self.script_obj.portrait_alpha = 0xff;
                        self.unlock_cg_if_valid(4);
                    }
                    0x4a21e8 => {
                        self.script_obj.bg_slot = arg;
                        self.script_obj.cg_slot = -1;
                    }
                    0x4854a8 => {
                        self.script_obj.bg_slot = arg;
                        match arg2 {
                            1 => self.script_obj.arg0 = 0,
                            2 => load_cg(self, 0xd3),
                            3 => {
                                self.script_obj.arg0 = 0;
                                self.script_obj.cg_slot = 0;
                            }
                            _ => {}
                        }
                    }
                    0x487908 => {
                        self.script_obj.bg_slot = arg;
                        load_cg(self, 0xd8);
                    }
                    0x485b50 => {
                        self.script_obj.bg_slot = arg;
                        if arg2 == 1 {
                            load_cg(self, 0xd9);
                        } else if arg2 == 2 {
                            self.script_obj.speaker_va = 0;
                            self.script_obj.cg_slot = 0;
                            self.script_obj.arg0 = 0;
                        }
                    }
                    0x486918 => {
                        self.script_obj.bg_slot = arg;
                        self.script_obj.arg0 = 0xc;
                        self.script_obj.speaker_va = 0;
                    }
                    0x486090 => {
                        self.script_obj.bg_slot = arg;
                        self.script_obj.speaker_va = 0;
                        load_cg(self, 0xdd);
                    }
                    0x4850e8 => {
                        self.script_obj.bg_slot = arg;
                        self.script_obj.speaker_va = 0;
                        load_cg(self, 0xda);
                    }
                    0x486498 => {
                        self.script_obj.bg_slot = arg;
                        self.script_obj.speaker_va = 0;
                        load_cg(self, 0xde);
                    }
                    _ => {
                        self.script_obj.bg_slot = arg;
                    }
                }
                Ok(StepControl::Advance(1))
            }
            other => bail!(
                "Open: behaviour `{}` at RVA {:#x} has no handler for script record kind {other:#x}",
                dialogue_behaviour().name,
                dialogue_behaviour().rva
            ),
        }
    }

    fn dispatch_boundary_loaded(
        &mut self,
        base_rva: u32,
        base_va: u32,
        boundary_rva: u32,
    ) -> Result<Option<Advance>> {
        let image_base = self.image_base()?;
        let image_bytes = self.image.clone();
        match Self::dispatch_with_state(
            base_va,
            image_base,
            boundary_rva,
            &mut self.sched,
            image_bytes.as_deref(),
        )? {
            PageDispatch::NextPage {
                base_rva: loaded,
                effect,
            } => {
                let image = image_bytes.with_context(|| {
                    format!(
                        "the page scheduler at {base_rva:#010x} has no executable bytes: a page \
                         opens from the user's game.exe .data"
                    )
                })?;
                let page = ScriptPage::rebuild(&image, loaded).with_context(|| {
                    format!("reopen the page the scheduler row loaded at {loaded:#010x}")
                })?;
                self.cursor = Some(ScriptCursor {
                    page,
                    index: 0,
                    revealed: 0,
                    line_len: 0,
                });
                self.pending = Some(effect);
                self.choice = None;
                self.choice_hover = 0;
                self.transition = effect.transition().unwrap_or(self.transition);
                self.sched.script_state = effect.resolved_script_state();
                Ok(None)
            }
            PageDispatch::End { effect } => {
                self.transition = effect.transition().unwrap_or(self.transition);
                self.pending = Some(effect);
                self.choice = None;
                self.choice_hover = 0;
                // Intro-to-prologue gate (`0x1b909`/`0x1ba3f`): if intro active & transition 0x0f,
                // load PROLOGUE_PAGE_RVA and clear transition (`0x1b91b`-`0x1b92f`).
                if self.intro && self.transition == PROLOGUE_GATE_TRANSITION {
                    let image = image_bytes.with_context(|| {
                        format!(
                            "the prologue gate {PROLOGUE_GATE_RVAS:#x?} has no executable bytes: \
                             its page opens from the user's game.exe"
                        )
                    })?;
                    let page =
                        ScriptPage::rebuild(&image, PROLOGUE_PAGE_RVA).with_context(|| {
                            format!(
                                "the prologue gate {PROLOGUE_GATE_RVAS:#x?} loads page \
                                 {PROLOGUE_PAGE_RVA:#010x}"
                            )
                        })?;
                    self.cursor = Some(ScriptCursor {
                        page,
                        index: 0,
                        revealed: 0,
                        line_len: 0,
                    });
                    self.transition = 0;
                    self.sched.script_state = 1;
                    return Ok(None);
                }
                self.scene = if self.intro {
                    match base_rva {
                        INTRO_SCENE_RVA => Some(SceneStep::Briefing),
                        PROLOGUE_TAIL_RVA => Some(SceneStep::Tutorial),
                        _ => None,
                    }
                } else {
                    None
                };
                self.cursor = None;
                Ok(Some(Advance::Ended))
            }
        }
    }

    fn advance_or_dispatch(&mut self, from_confirm: bool) -> Result<Advance> {
        let mut consumed_any = false;
        let mut index = {
            let cursor = self
                .cursor
                .as_ref()
                .context("the page scheduler has no open cursor")?;
            if from_confirm {
                cursor.index + 1
            } else {
                cursor.index
            }
        };
        loop {
            let Some((base_rva, base_va, boundary_rva, image_base, page)) = (|| -> Result<_> {
                let cursor = self
                    .cursor
                    .as_ref()
                    .context("the page scheduler has no open cursor")?;
                let image_base = self.image_base()?;
                Ok((
                    cursor.page.base_rva(),
                    cursor.page.base_va(),
                    cursor.page.boundary_rva(),
                    image_base,
                    cursor.page.clone(),
                ))
            })().ok()
            else {
                return Ok(Advance::NoPage);
            };
            let steps = page.steps();
            match steps.get(index) {
                Some(PageStep::TextLine { .. }) => {
                    if let Some(cursor) = self.cursor.as_mut() {
                        cursor.index = index;
                    }
                    self.begin_line()?;
                    return Ok(match self.current_line() {
                        Some(line) => Advance::Line(line),
                        None => bail!(
                            "script page at {base_rva:#010x} lost its text line at index {index}"
                        ),
                    });
                }
                Some(PageStep::Speaker { name_va }) => {
                    self.script_obj.speaker_va = *name_va;
                    index += 1;
                    consumed_any = true;
                }
                Some(PageStep::Choice { kind, labels }) => {
                    let record_rva = page.record_rva(index);
                    if let Some(cursor) = self.cursor.as_mut() {
                        cursor.index = index;
                    }
                    self.choice = Some(ScriptChoice {
                        record_rva,
                        kind: *kind,
                        labels: labels.clone(),
                    });
                    self.choice_hover = 1;
                    return Ok(Advance::Choice);
                }
                Some(PageStep::Marker { kind }) | Some(PageStep::Command { kind, .. }) => {
                    let record_rva = page.record_rva(index);
                    let raw_args = page.step_args(index).unwrap_or([0, 0, 0]);
                    match self.execute_record_step(
                        base_va,
                        image_base,
                        index,
                        *kind,
                        raw_args,
                        steps,
                        &page.step_args,
                    )? {
                        StepControl::Advance(delta) => {
                            index += delta;
                            consumed_any = true;
                        }
                        StepControl::JumpPage {
                            target_va,
                            record_index,
                        } => {
                            let target_rva = target_va.checked_sub(image_base).with_context(|| {
                                format!(
                                    "the kind {kind:#x} record {record_rva:#010x} of page \
                                     {base_va:#010x} loads {target_va:#010x}, below image base \
                                     {image_base:#010x}"
                                )
                            })?;
                            let image = self.image.clone().with_context(|| {
                                format!(
                                    "the kind {kind:#x} record {record_rva:#010x} needs the \
                                     executable bytes the page opened from"
                                )
                            })?;
                            let loaded = ScriptPage::rebuild(&image, target_rva).with_context(|| {
                                format!(
                                    "the kind {kind:#x} record {record_rva:#010x} of page \
                                     {base_va:#010x} loads page {target_va:#010x}"
                                )
                            })?;
                            let target_record =
                                loaded.base_rva() + record_index as u32 * SCRIPT_RECORD_BYTES as u32;
                            let resolved_index = (0..loaded.steps().len())
                                .find(|&i| loaded.record_rva(i) == target_record)
                                .with_context(|| {
                                    format!(
                                        "the target page {target_va:#010x} has no record at \
                                         {target_record:#010x} (index {record_index})"
                                    )
                                })?;
                            self.cursor = Some(ScriptCursor {
                                page: loaded,
                                index: resolved_index,
                                revealed: 0,
                                line_len: 0,
                            });
                            self.choice = None;
                            self.choice_hover = 0;
                            self.sched.script_state = 1;
                            index = resolved_index;
                            consumed_any = true;
                        }
                    }
                }
                Some(PageStep::PageBoundary) => {
                    if !from_confirm && !consumed_any {
                        bail!(
                            "script page at {base_rva:#010x} starts with its boundary record: \
                             nothing to present"
                        );
                    }
                    if let Some(ended) =
                        self.dispatch_boundary_loaded(base_rva, base_va, boundary_rva)?
                    {
                        return Ok(ended);
                    }
                    index = 0;
                    consumed_any = false;
                }
                None => bail!(
                    "script page at {base_rva:#010x} ends without a page boundary: the rebuild \
                     guarantees one before a page is opened"
                ),
            }
        }
    }

    /// The scripted page on screen, if any.
    pub fn page(&self) -> Option<&ScriptPage> {
        self.cursor.as_ref().map(|cursor| &cursor.page)
    }

    /// The text line on screen.
    pub fn current_line(&self) -> Option<ScriptLine> {
        let cursor = self.cursor.as_ref()?;
        match cursor.page.steps().get(cursor.index)? {
            PageStep::TextLine { segment, voice } => Some(ScriptLine {
                segment: *segment,
                voice: *voice,
            }),
            _ => None,
        }
    }

    /// The speaker name in force at the presented line: the last speaker
    /// record at or before it (`0` is the measured null pointer and clears the
    /// name).
    pub fn current_speaker(&self) -> Option<u32> {
        let cursor = self.cursor.as_ref()?;
        let step = cursor.page.steps()[..=cursor.index]
            .iter()
            .rev()
            .find(|step| matches!(step, PageStep::Speaker { .. }))?;
        match step {
            PageStep::Speaker { name_va } if *name_va != 0 => Some(*name_va),
            _ => None,
        }
    }

    /// The captured choice group waiting for an answer, if any.
    pub fn choice(&self) -> Option<&ScriptChoice> {
        self.choice.as_ref()
    }

    /// The 1-based hover of the waiting choice (0 when no choice waits).
    pub fn choice_hover(&self) -> u32 {
        if self.choice.is_some() {
            self.choice_hover
        } else {
            0
        }
    }

    /// Move the choice hover by `delta` options, wrapping.
    ///
    /// The native loop is pointer-driven (the 1-based word at `obj+0x8c`,
    /// `0x38881`); the delivery frame's D-pad is the port's binding, declared
    /// like the title menu's.
    pub fn move_choice(&mut self, delta: i32) -> bool {
        let Some(choice) = self.choice.as_ref() else {
            return false;
        };
        let count = choice.labels.len() as i64;
        if count == 0 {
            return false;
        }
        let hover = i64::from(self.choice_hover.max(1));
        self.choice_hover = ((hover - 1 + i64::from(delta)).rem_euclid(count) + 1) as u32;
        true
    }

    /// The option whose hit band contains the point, if a group waits.
    ///
    /// This is the native hit loop's own test (`0x438817`–`0x43887b`): the
    /// pointer enters one row band and stores its 1-based word at `obj+0x8c`.
    pub fn choice_at(&self, x: i32, y: i32) -> Option<usize> {
        let choice = self.choice.as_ref()?;
        let count = choice.labels.len();
        (0..count).find(|index| point_in(choice_rect_for(count, *index), x, y))
    }

    /// Store the 1-based hover for `option` (0-based); an out-of-range option
    /// changes nothing.
    pub fn select_choice(&mut self, option: usize) -> bool {
        let Some(choice) = self.choice.as_ref() else {
            return false;
        };
        if option >= choice.labels.len() {
            return false;
        }
        self.choice_hover = option as u32 + 1;
        true
    }

    /// Answer the waiting choice with its hovered option.
    ///
    /// The option runs the page's measured action ([`CHOICE_PAGE_ARMS`]): the
    /// tutorial page loads `0x489318`/`0x489420`/`0x488e38`, and the later
    /// scene pages load their own arms. An option whose measured arm stores a
    /// controller destination or a script-state word fails with that arm's RVA
    /// ([`CHOICE_OTHER_ARMS`]); a page outside the recovered table fails with
    /// its page base and the group's record. The selected branch's page then
    /// presents its first line.
    pub fn answer_choice(&mut self) -> Result<Advance> {
        let index = self.choice_hover.max(1) as usize - 1;
        self.answer_choice_at(index)
    }

    fn answer_choice_at(&mut self, index: usize) -> Result<Advance> {
        let Some(choice) = self.choice.as_ref() else {
            bail!("no choice group waits: nothing to answer");
        };
        let record_rva = choice.record_rva;
        let kind = choice.kind;
        let count = choice.labels.len();
        if index >= count {
            bail!(
                "the choice group at {record_rva:#010x} has {count} options; option {} is out of \
                 range",
                index + 1
            );
        }
        let base_va = self
            .cursor
            .as_ref()
            .context("a choice group without a page cursor")?
            .page
            .base_va();
        let Some(arm) = choice_page_arm(base_va, kind, index) else {
            if let Some(other) = choice_other_arm(base_va, kind, index) {
                bail!(
                    "choice-menus: the group at {record_rva:#010x} (page base {base_va:#010x}, \
                     kind {kind:#x}, option {}) is the measured arm {:#010x}, which {}; the port \
                     does not reproduce that arm",
                    index + 1,
                    other.site,
                    other.action
                );
            }
            bail!(
                "choice-menus: the group at {record_rva:#010x} (page base {base_va:#010x}, kind \
                 {kind:#x}) has {count} options and option {} has no recovered page-load arm; \
                 the page is outside the kind-7/9 action table decoded at 0x4387de/0x438c31",
                index + 1
            );
        };
        let target = arm.target;
        let site = arm.site;
        let image_base = self.image_base()?;
        let loaded = target.checked_sub(image_base).with_context(|| {
            format!(
                "the choice answer at {site:#010x} loads {target:#010x}, below the image base \
                 {image_base:#010x}"
            )
        })?;
        let image = self
            .image
            .clone()
            .context("the choice answer needs the executable bytes the page opened from")?;
        let page = ScriptPage::rebuild(&image, loaded).with_context(|| {
            format!(
                "the choice answer for page {base_va:#010x} option {} ({site:#010x}) loads page \
                 {target:#010x}",
                index + 1
            )
        })?;
        self.choice = None;
        self.choice_hover = 0;
        self.cursor = Some(ScriptCursor {
            page,
            index: 0,
            revealed: 0,
            line_len: 0,
        });
        self.sched.script_state = 1;
        self.advance_or_dispatch(false)
    }

    /// Units revealed of the current line.
    pub fn revealed(&self) -> Option<u32> {
        self.cursor.as_ref().map(|cursor| cursor.revealed)
    }

    /// Stored length of the current line, in UTF-16 units.
    pub fn line_len(&self) -> Option<u32> {
        self.cursor.as_ref().map(|cursor| cursor.line_len)
    }

    /// One tick of the reveal ramp: `inc eax` at `0x38f07` while the revealed
    /// count is below the stored length. A choice or a closed page ticks
    /// nothing.
    pub fn tick(&mut self) {
        if let Some(cursor) = self.cursor.as_mut() {
            if cursor.revealed < cursor.line_len {
                cursor.revealed += 1;
            }
        }
    }

    /// The Ctrl release completes the reveal (`0x38f21`–`0x38f3f`) without
    /// advancing; the next confirm edge advances. Returns whether a reveal was
    /// still running.
    pub fn fill(&mut self) -> bool {
        let Some(cursor) = self.cursor.as_mut() else {
            return false;
        };
        let busy = cursor.revealed < cursor.line_len;
        cursor.revealed = cursor.line_len;
        busy
    }

    /// Take the effect the last boundary dispatch recorded, if the adapter has
    /// not consumed it yet.
    pub fn take_effect(&mut self) -> Option<PageEffect> {
        self.pending.take()
    }

    /// Advances one line on a host confirmation edge.
    ///
    /// Returns [`Advance::Waiting`] until the reveal is complete, consumes
    /// speaker, marker and command records via [`Self::execute_record_step`],
    /// presents the next text line, captures a choice group, or dispatches at the
    /// page boundary (`0x38f6f` -> `0x315a0`). A failed advance leaves the current
    /// line untouched.
    pub fn confirm(&mut self) -> Result<Advance> {
        if self.choice.is_some() {
            // The hit loop is live while a group waits: a confirm edge answers
            // the hovered option (the pointer or D-pad stored it), exactly as
            // the native body's option arm runs.
            return self.answer_choice();
        }
        let Some(cursor) = self.cursor.as_ref() else {
            return Ok(Advance::NoPage);
        };
        if cursor.revealed < cursor.line_len {
            return Ok(Advance::Waiting);
        }
        self.advance_or_dispatch(true)
    }

    /// The PE image base of the kept executable bytes.
    fn image_base(&self) -> Result<u32> {
        let image = self
            .image
            .as_ref()
            .context("the page scheduler has no executable bytes")?;
        Ok(PeImage::parse(image)?.image_base())
    }
}

/// The story stage: presents one line or menu at a time and waits for input.
#[derive(Debug)]
pub struct Story {
    style: Style,
    page: Option<Page>,
    menu: Option<Menu>,
    scheduler: PageScheduler,
}

impl Story {
    /// A stage that presents in `style`; nothing is shown until [`Story::present`]
    /// or [`Story::open_menu`] runs.
    pub fn new(style: Style) -> Self {
        Self {
            style,
            page: None,
            menu: None,
            scheduler: PageScheduler::new(),
        }
    }

    /// The page currently waiting for input, if any.
    pub fn page(&self) -> Option<&Page> {
        self.page.as_ref()
    }

    /// The menu currently waiting for input, if any.
    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    /// Presents one line and yields [`VmYield::WaitForInput`].
    ///
    /// The segment is resolved by id in the runtime-rebuilt table, formatted,
    /// laid out by the shared shaper at [`Style::bounds`] width, and split into
    /// the rows the shaper wrapped. A page that the display rectangle cannot
    /// hold fails visibly: silently dropping the tail of a line would hide the
    /// unported page overflow.
    pub fn present(
        &mut self,
        service: &mut dyn TextService,
        table: &TextTable,
        line: Line<'_>,
    ) -> Result<VmYield> {
        let Some(segment) = table.get(line.segment) else {
            bail!(
                "text segment {:#010x} is not in the rebuilt pool",
                line.segment
            );
        };
        let text = format_segment(segment, line.values)?;
        let characters = text.chars().count();
        let run = TextRun {
            text,
            font: self.style.font.clone(),
            size_px: self.style.size_px,
            bounds: self.style.bounds,
            color: self.style.color,
            layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
        };
        let glyphs = service.layout(&run)?;
        if glyphs.len() != characters {
            bail!(
                "text segment {:#010x} needs {characters} glyphs but the shared layout returned {}: \
                 the {}x{} display rectangle clips the line and page overflow is unrecovered \
                 (probe §4.3)",
                line.segment,
                glyphs.len(),
                run.bounds.width,
                run.bounds.height
            );
        }
        let rows = wrap_rows(&glyphs, self.style.bounds.width)?;
        self.page = Some(Page { segment: line.segment, rows, glyphs });
        Ok(VmYield::WaitForInput)
    }

    /// Shows `menu` and waits for input, replacing any menu already shown. A
    /// presented page is left untouched: the menu is an added layer, and only
    /// [`Story::resume`] ends a wait.
    pub fn open_menu(&mut self, menu: Menu) {
        self.menu = Some(menu);
    }

    /// Ends the wait when the host reports an input edge. A stray edge consumes
    /// nothing; the return value says whether a page or menu was waiting.
    pub fn resume(&mut self, advance: bool) -> bool {
        if !advance {
            return false;
        }
        let page = self.page.take().is_some();
        let menu = self.menu.take().is_some();
        page || menu
    }

    /// Presents the first text line of `page` rebuilt from `image`, the
    /// scripted page the new-game start loads (`0x488a78`), and keeps the page
    /// for [`Story::confirm_line`].
    ///
    /// The executable bytes are kept so a scheduler dispatch that loads the
    /// next page reopens it from the same file.
    pub fn open_page(&mut self, image: Arc<[u8]>, page: ScriptPage) -> Result<()> {
        self.scheduler.open(image, page)
    }

    /// Present the new-game intro page and set the intro-run flag the new-game
    /// arm stores right after it (`0x4082b4`/`0x4082be`, word `0xc4bc338`).
    pub fn open_intro(&mut self, image: Arc<[u8]>, page: ScriptPage) -> Result<()> {
        self.scheduler.open_intro(image, page)
    }

    /// Run the measured scene step a closed page queued (`0x4088f6` or
    /// `0x41745c`), presenting the new page's first line or choice.
    pub fn advance_scene(&mut self) -> Result<Option<Advance>> {
        self.scheduler.advance_scene()
    }

    /// The 1-based hover of the waiting choice (0 when no choice waits).
    pub fn choice_hover(&self) -> u32 {
        self.scheduler.choice_hover()
    }

    /// Move the choice hover by `delta` options, wrapping.
    pub fn move_choice(&mut self, delta: i32) -> bool {
        self.scheduler.move_choice(delta)
    }

    /// The option whose hit band contains the point, if a choice waits.
    pub fn choice_at(&self, x: i32, y: i32) -> Option<usize> {
        self.scheduler.choice_at(x, y)
    }

    /// Store the 1-based hover for `option` (0-based).
    pub fn select_choice(&mut self, option: usize) -> bool {
        self.scheduler.select_choice(option)
    }

    /// Answer the waiting choice with its hovered option and present the
    /// selected branch's first line.
    pub fn answer_choice(&mut self) -> Result<Advance> {
        self.scheduler.answer_choice()
    }

    /// The scripted page on screen, if any.
    pub fn script(&self) -> Option<&ScriptPage> {
        self.scheduler.page()
    }

    /// The text line on screen.
    pub fn current_line(&self) -> Option<ScriptLine> {
        self.scheduler.current_line()
    }

    /// The speaker name in force at the presented line (a stored UTF-16 run
    /// pointer), if any.
    pub fn current_speaker(&self) -> Option<u32> {
        self.scheduler.current_speaker()
    }

    /// The captured choice group waiting for an answer, if any.
    pub fn current_choice(&self) -> Option<&ScriptChoice> {
        self.scheduler.choice()
    }

    /// Live `0xC4BDF58` script state word (`0` idle / post-scheduler, `1` active page,
    /// or explicit `2`/`4`/`5` written by a boundary row).
    pub const fn script_state(&self) -> u32 {
        self.scheduler.script_state()
    }

    /// Read-only view of the live page scheduler state.
    pub const fn sched_state(&self) -> &schedule::SchedState {
        self.scheduler.sched_state()
    }

    /// Mutable access to the live page scheduler state for game-state synchronization.
    pub fn sched_state_mut(&mut self) -> &mut schedule::SchedState {
        self.scheduler.sched_state_mut()
    }

    /// Read-only view of the `0x36bd0` script-object state.
    pub const fn script_obj(&self) -> &ScriptObjState {
        self.scheduler.script_obj()
    }

    /// Mutable access to the `0x36bd0` script-object state.
    pub fn script_obj_mut(&mut self) -> &mut ScriptObjState {
        self.scheduler.script_obj_mut()
    }

    /// Take the effect the last page-boundary dispatch recorded, if the
    /// adapter has not consumed it yet.
    pub fn take_effect(&mut self) -> Option<PageEffect> {
        self.scheduler.take_effect()
    }

    /// One tick of the reveal ramp (the native body call `0x3b161`).
    pub fn tick_line(&mut self) {
        self.scheduler.tick();
    }

    /// The Ctrl release completes the reveal without advancing.
    pub fn fill_line(&mut self) -> bool {
        self.scheduler.fill()
    }

    /// A confirmed input edge advances the scripted line (the native confirm
    /// mask `0x38f47`: left press or Ctrl key-up).
    pub fn confirm_line(&mut self) -> Result<Advance> {
        self.scheduler.confirm()
    }

    /// Units revealed of the current line, for tests and diagnostics.
    pub fn revealed(&self) -> Option<u32> {
        self.scheduler.revealed()
    }

    /// Stored length of the current line, in UTF-16 units.
    pub fn line_len(&self) -> Option<u32> {
        self.scheduler.line_len()
    }
}

/// Split shared-layout glyphs into the rows the shaper wrapped.
///
/// The shaper starts a new row at the display width by moving the baseline and
/// resetting the pen, so either change marks a boundary. A multi-glyph row that
/// still exceeds the fixed width is a shaper contract violation and fails by
/// name instead of being presented wider than its window; a lone glyph wider
/// than the window cannot be broken and is kept as the shaper placed it.
fn wrap_rows(glyphs: &[Glyph], width: u32) -> Result<Vec<Row>> {
    let limit = i64::from(width) * FIXED_ONE;
    let mut rows = Vec::new();
    let mut start = 0usize;
    for index in 1..glyphs.len() {
        let previous = &glyphs[index - 1];
        let current = &glyphs[index];
        if current.y_26_6 != previous.y_26_6 || current.x_26_6 < previous.x_26_6 {
            push_row(glyphs, start, index, limit, &mut rows)?;
            start = index;
        }
    }
    push_row(glyphs, start, glyphs.len(), limit, &mut rows)?;
    Ok(rows)
}

fn push_row(
    glyphs: &[Glyph],
    start: usize,
    end: usize,
    limit: i64,
    rows: &mut Vec<Row>,
) -> Result<()> {
    if start == end {
        return Ok(());
    }
    let first = &glyphs[start];
    let last = &glyphs[end - 1];
    let advance = i64::from(last.x_26_6) + i64::from(last.advance_26_6) - i64::from(first.x_26_6);
    if end - start > 1 && advance > limit {
        bail!(
            "wrapped row {} spans {advance} 26.6 units, wider than the fixed {limit} display: \
             the shared shaper did not wrap it",
            rows.len() + 1
        );
    }
    rows.push(Row {
        glyphs: start..end,
        baseline_26_6: first.y_26_6,
        advance_26_6: i32::try_from(advance).context("row advance exceeds the i32 glyph range")?,
    });
    Ok(())
}
