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
//! pointer, `0` is a measured null), 2/`0x0c`/`0x0d` a command (`+0x04` the
//! argument word, semantics unrecovered), 6–9 a choice of 2–5 options (one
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
//! * the line advance reads `[page base + index*0x18 + 0x14]` (`0x438d9f`–
//!   `0x438ee3`) and tests the *next* record's kind for `0x16` before it
//!   increments the index (`cmp …,0x16` at RVA `0x38f6f`); the boundary calls
//!   the page scheduler RVA `0x315a0` with the script object only, so the
//!   dispatch key is the *current page base* (`[obj+0x0c]`), not the record
//!   behind the boundary. That scheduler's page row table is the named
//!   `Open` of `dialogue-sequencing`, so reaching it reports the page base,
//!   the boundary record and the candidate instead of skipping them (S8: the
//!   owner requires the complete native behaviour, not a playable subset);
//! * per-scene dialogue sequencing beyond the first page is not recovered. The
//!   text-heavy bodies `0x42c9f`, `0x10000a`, `0x1baa0`, `0xf1bd` and `0x421d5`
//!   (probe §4.3) stay the named `Open` [`open_scene`] failure, so reaching a
//!   scene reports its RVA and behaviour name instead of skipping it.
//!
//! The only presentation seam is [`TextService::layout`]: this module hands the
//! shared shaper one [`TextRun`] and never shapes or rasterises a glyph itself.
//! It is also handed no [`crysirror_core::service::HostServices`] handle, so no
//! write path exists in this module at all.

use std::ops::Range;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    service::{Glyph, SIMPLE_TEXT_LAYOUT, TextService},
    state::{Color, Rect, TextRun},
    vm::VmYield,
};

use crate::text::{PeImage, TextSegment, TextTable};

/// Behaviour name the profile's `Open` rows report next to their RVA.
pub const SCENE_BEHAVIOUR: &str = "dialogue display and per-scene text sequencing";

/// Dialogue scene bodies whose per-scene sequencing is unrecovered (probe §4.3,
/// `0x42c9f` 8 references, `0x10000a` 4, `0x1baa0` 4, `0xf1bd` 3, `0x421d5` 3).
pub const DIALOGUE_SCENES: [u32; 5] = [0x42c9f, 0x10000a, 0x1baa0, 0xf1bd, 0x421d5];

/// One pixel in 26.6 fixed point: 64 units per pixel, the unit of [`Glyph`]
/// positions.
const FIXED_ONE: i64 = 64;

/// The failure a scene body is reached with: a named `Open` carrying the RVA and
/// the behaviour name for the profile's dialogue bodies, and a named miss for
/// any other body.
pub fn open_scene(rva: u32) -> anyhow::Error {
    if DIALOGUE_SCENES.contains(&rva) {
        anyhow::anyhow!(
            "Open: {SCENE_BEHAVIOUR} is unrecovered for scene {rva:#010x}: the text-heavy body \
             needs its dialogue order before the scene can run (probe §4.3)"
        )
    } else {
        anyhow::anyhow!(
            "unknown dialogue scene {rva:#010x}: it is not one of the profile's dialogue bodies \
             {DIALOGUE_SCENES:?} ({SCENE_BEHAVIOUR}, probe §4.3)"
        )
    }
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
/// Record kinds at `+0x00` that carry a command word at `+0x04`: `2` stores it
/// to `obj+0x30` (RVA `0x1eb4b`–`0x1eb5c`; measured values
/// `1/5/6/7/0xb/-1/-11`), `0x0c` sets side state with the word unread (RVA
/// `0x1e961`–`0x1e96f`) and `0x0d` stores it to `obj+0xa8` with a call (RVA
/// `0x3761b`–`0x37686`). Every argument's meaning is unrecovered.
pub const KIND_COMMANDS: [u32; 3] = [2, 0x0c, 0x0d];
/// First choice record kind: `6`–`9` carry `2`–`5` option labels, one `+0x14`
/// pointer per consecutive record (measured run `0x0881d8`–`0x088208`: three
/// kind-7 records, one label each; kind 7 reads `+0x14`/`+0x2c`/`+0x44` from
/// RVA `0x387de`).
pub const KIND_CHOICE_FIRST: u32 = 6;
/// Last choice record kind.
pub const KIND_CHOICE_LAST: u32 = 9;
/// Record kind at `+0x00`: the page boundary (`cmp …,0x16` at RVA `0x38f6f`).
pub const KIND_PAGE_BREAK: u32 = 0x16;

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
    /// Kinds 2/`0x0c`/`0x0d`: a command. `arg` is the `+0x04` word whose
    /// meaning is unrecovered for every command kind.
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
    /// Kind `0x16`: the page boundary that ends a page.
    PageBoundary,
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
    steps: Vec<PageStep>,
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
            let voice = read(0x0c)? as i32;
            let name = read(0x10)?;
            let text = read(0x14)?;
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
                    records += 1;
                }
                kind if KIND_COMMANDS.contains(&kind) => {
                    steps.push(PageStep::Command { kind, arg });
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
                    records += count;
                    rva += count as u32 * SCRIPT_RECORD_BYTES as u32;
                    continue;
                }
                KIND_PAGE_BREAK => {
                    steps.push(PageStep::PageBoundary);
                    return Ok(Self { base_rva, steps });
                }
                other => bail!(
                    "script record {rva:#010x} carries kind {other:#x}: the page rebuild admits \
                     only {KIND_TEXT} (text line), {KIND_SPEAKER} (speaker), {KIND_COMMANDS:#x?} \
                     (commands), {KIND_CHOICE_FIRST}..={KIND_CHOICE_LAST} (choices) and \
                     {KIND_PAGE_BREAK:#x} (page boundary)"
                ),
            }
            rva += SCRIPT_RECORD_BYTES as u32;
        }
    }

    /// Record address the page was rebuilt from (the scheduler key `[obj+0x0c]`).
    pub const fn base_rva(&self) -> u32 {
        self.base_rva
    }

    /// Steps in table order, from the base through the page boundary.
    pub fn steps(&self) -> &[PageStep] {
        &self.steps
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

/// Check that `va` addresses one NUL-terminated UTF-16LE run inside the
/// readable text sections, every unit passing the pool's repertoire predicate.
///
/// The native code dereferences text, speaker and label words as strings with
/// no further table, so the pointer must be readable UTF-16 and nothing else:
/// a word outside `.rdata`/`.trstr` (the BSS buffer `0xc4f7150` of record
/// `0x088e38` is such a word) is a runtime pointer, not stored text, and fails
/// by name. The one-unit runs are admitted: the measured line `0x452464` and
/// name `0x452424` are single units, below the pool's two-unit admission.
fn check_text_run(image: &PeImage, exe_bytes: &[u8], va: u32) -> Result<()> {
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
        let mut units = 0usize;
        while at + 2 <= data.len() {
            let unit = u16::from_le_bytes([data[at], data[at + 1]]);
            if unit == 0 {
                ensure!(
                    units > 0,
                    "text pointer {va:#010x} points at an empty run inside {section}: a line, \
                     name or label carries at least one unit"
                );
                return Ok(());
            }
            ensure!(
                crate::text::is_text_unit(unit),
                "text pointer {va:#010x} carries unit {unit:#06x}, which is outside the pool's \
                 text repertoire"
            );
            units += 1;
            at += 2;
        }
        bail!("text pointer {va:#010x} has no NUL terminator inside {section}");
    }
    bail!(
        "text pointer {va:#010x} lies in no readable `.rdata`/`.trstr` run: it is a runtime \
         buffer address, not stored text"
    )
}

/// The named `Open` a page-boundary crossing reports.
///
/// The native boundary calls the page scheduler `0x315a0` with the script
/// object only; its dispatch key is the current page base (`[obj+0x0c]`), and
/// the record behind the boundary is only the next page-base candidate. The
/// page row table (`0x488ad8 -> 0x488ec8` for the first scene) is the
/// unrecovered `dialogue-sequencing` work, so the failure carries the page
/// base, the boundary record and the candidate instead of skipping the stream.
fn page_scheduler_open(page_rva: u32, boundary_rva: u32, next_rva: u32) -> anyhow::Error {
    let row = crate::rules::behaviour("dialogue-sequencing")
        .expect("the behaviour inventory carries the dialogue-sequencing row");
    anyhow::anyhow!(
        "Open: behaviour `{}` at RVA {:#x} is not implemented; the page boundary \
         {boundary_rva:#010x} ends the page based at {page_rva:#010x}, which is the page \
         scheduler 0x315a0 dispatch key ([obj+0x0c]); the record behind the boundary, \
         {next_rva:#010x}, is only the next page-base candidate, and the page row table \
         (0x488ad8 -> 0x488ec8 for the first scene) is not recovered",
        row.name,
        row.rva
    )
}

/// The story stage: presents one line or menu at a time and waits for input.
#[derive(Debug)]
pub struct Story {
    style: Style,
    page: Option<Page>,
    menu: Option<Menu>,
    script: Option<ScriptCursor>,
}

/// The scripted page on screen: the rebuilt page and the step index of the
/// line shown (the native `[obj+0x3c]` line index).
#[derive(Debug)]
struct ScriptCursor {
    page: ScriptPage,
    index: usize,
}

impl Story {
    /// A stage that presents in `style`; nothing is shown until [`Story::present`]
    /// or [`Story::open_menu`] runs.
    pub fn new(style: Style) -> Self {
        Self {
            style,
            page: None,
            menu: None,
            script: None,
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

    /// Presents the first text line of `page`, the scripted page the new-game
    /// start loads (`0x488a78`), and keeps the page for
    /// [`Story::advance_line`].
    ///
    /// The whole line is presented at once; the native typewriter (one
    /// revealed unit per tick at RVA `0x38f07`) is a recorded known difference
    /// of the port (README). A page without a text line has nothing to present
    /// and fails by name.
    pub fn open_page(&mut self, page: ScriptPage) -> Result<()> {
        let Some(index) = page.first_line() else {
            bail!(
                "script page at {:#010x} carries no text line: nothing to present",
                page.base_rva()
            );
        };
        self.script = Some(ScriptCursor { page, index });
        Ok(())
    }

    /// The scripted page on screen, if any.
    pub fn script(&self) -> Option<&ScriptPage> {
        self.script.as_ref().map(|cursor| &cursor.page)
    }

    /// The text line on screen.
    pub fn current_line(&self) -> Option<ScriptLine> {
        let cursor = self.script.as_ref()?;
        match cursor.page.steps().get(cursor.index)? {
            PageStep::TextLine { segment, voice } => Some(ScriptLine {
                segment: *segment,
                voice: *voice,
            }),
            _ => None,
        }
    }

    /// Advances one line on a host input edge.
    ///
    /// Returns the new line, or `None` when no scripted page is open. The
    /// native body inspects the *next* record first and only then increments
    /// the line index (`cmp …,0x16` at RVA `0x38f6f`); crossing the page
    /// boundary is the named `Open` of [`page_scheduler_open`], and a failed
    /// advance leaves the current line untouched. A step of another kind is
    /// not skipped: its consumer body is named `Open` work as well.
    pub fn advance_line(&mut self) -> Result<Option<ScriptLine>> {
        let Some(cursor) = self.script.as_mut() else {
            return Ok(None);
        };
        let page = &cursor.page;
        match page.steps().get(cursor.index + 1) {
            Some(PageStep::TextLine { .. }) => cursor.index += 1,
            Some(PageStep::PageBoundary) => {
                return Err(page_scheduler_open(
                    page.base_rva(),
                    page.boundary_rva(),
                    page.next_base_rva(),
                ));
            }
            Some(step) => {
                let rva = page.record_rva(cursor.index + 1);
                let what = match step {
                    PageStep::Speaker { .. } => "a speaker record".to_owned(),
                    PageStep::Command { kind, arg } => {
                        format!("a kind {kind:#x} command record (argument {arg:#x})")
                    }
                    PageStep::Choice { kind, labels } => format!(
                        "a kind {kind:#x} choice record with {} options",
                        labels.len()
                    ),
                    PageStep::TextLine { .. } | PageStep::PageBoundary => unreachable!(),
                };
                bail!(
                    "Open: script record {rva:#010x} after the presented line is {what}, whose \
                     consumer body is the named `dialogue-sequencing` work; the line advance \
                     0x38f6f does not skip it"
                );
            }
            None => bail!(
                "script page at {:#010x} ends without a page boundary: the rebuild guarantees \
                 one before a page is opened",
                page.base_rva()
            ),
        }
        Ok(self.current_line())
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
