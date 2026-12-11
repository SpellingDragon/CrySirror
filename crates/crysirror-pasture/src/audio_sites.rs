// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Every static audio trigger site of the installed `game.exe` (probe §4.2).
//!
//! One row per direct `call` into the WAV loader at `0x6e60`: 186 calls, the
//! count `audio::TRIGGER_SITE_COUNT` carries. The rows are a read of the
//! profile executable's bytes (SHA-256 `9c5f86d6...4bd5da67`); the program is
//! never executed and no game data is stored here, only RVAs and their
//! argument provenance.
//!
//! ## Method
//!
//! 1. Parse the PE image and decode `.text` (RVA `0x1000`, 303,763 B) as 32-bit
//!    x86. A direct `call` whose target is `0x6e60` is a trigger site.
//! 2. A linear sweep finds 186 such calls. A recursive descent from the entry
//!    point, every direct-call target and every
//!    `push ebp; mov ebp, esp` prologue reaches the same 186 addresses, so the
//!    count is not a sweep artefact.
//! 3. Each site formats its own path: `push <id>`, `push <form>`,
//!    `push <buffer>`, `call <sprintf>`, then `push <out>`, `push <buffer>`,
//!    `call 0x6e60`, then the player `0x6fd0`. The three UTF-16LE forms decide
//!    the group: `0x50754` `sound\bgm\%d.wav`, `0x50778` `sound\se\%d.wav`
//!    and `0x50798` `sound\voice\%d.wav`.
//! 4. The instruction that pushes the `%d` decides [`TriggerSite::source`] and
//!    [`TriggerSite::resolution`]. A `push imm` is a file number. A `push reg`
//!    is the file number when a `cmp reg, imm` and a guard jump past the call
//!    dominate the push, and is otherwise computed at run time. One call takes
//!    its `%d` from two paths.
//! 5. Every file number derived this way exists in the installation
//!    (`sound\bgm` 0..=12, `sound\se` 0..=25, `sound\voice` 0..=1289), which
//!    is the cross-check that the immediates are ids and not another argument.
//!
//! ## Resolved dynamic sites
//!
//! The ten `Register`/`Split` rows are no longer unnamed: each one's own block
//! computes the `%d` from a decoded shape, and [`Resolution`] carries it.
//!
//! | Site | Block | Recovered shape |
//! | --- | --- | --- |
//! | `0x001731` | `0x001240` | `rand() % 5 + 0x14` (`call [0x44c1b0]`, `idiv 5`, `add edx,0x14` @ `0x16fd`–`0x1717`) |
//! | `0x001ac1` | `0x001240` | per-page voice bank: the case word `[0xc4ceef4]` selects a base (`+0x96`…`+0x500`), a roll fills the offset (`0x17a9`–`0x1a1e`) |
//! | `0x0034b1` | `0x001240` | page `0xde` plays `rand() % 5 + 0x14`, else se `0x13` (`0x3475`–`0x3493`) |
//! | `0x01563e` | `0x015280` | the press path's `push ecx` with `ecx == 1` (`cmp ecx,1; jne` @ `0x15601`) |
//! | `0x0156d0` | `0x015280` | the same `%d` on the transition-3 path (`0x156c1`–`0x156d0`) |
//! | `0x01ec81` | `0x01eb40` | record `+0xc` when `> 0`; `-100` maps the character word `[0xc4bcfec]` through `{2:0xcf, 3:0x194, 4:0x25b, 6:0x3ee}` (`0x1eb70`–`0x1ec63`) |
//! | `0x038eca` | `0x036bd0` | record `+0xc` when `> 0`; `-101` maps the speaker record word `[0xc4bc580 + 0xa0 * speaker]` through `{2:0x15e, 3:0x226, 4:0x2ee, 6:0x40e}` (`0x38d99`–`0x38eb0`) |
//! | `0x039600` | `0x039130` | `rand() % 5 + 0x14` (`0x395d9`–`0x395e6`) |
//! | `0x0399f3` | `0x039130` | the same per-page voice bank, over the story object's case word `[esi+0xa8]` (`0x3967b`–`0x399b4`) |
//! | `0x039e0d` | `0x039a20` | pages `0x6d`/`0xde` play `rand() % 5 + 0x14`, else se `0x13` (`0x39dcd`–`0x39def`) |
//!
//! ## Blocks
//!
//! [`TriggerSite::block`] is the greatest start at or below the call, where the
//! start set is the entry point plus every direct-call target plus every
//! `push ebp; mov ebp, esp` prologue (246 starts, 42 of them own a site). A
//! block may hold more than one logical function: the program reaches bodies
//! through `call reg` and `call [mem]` as well (probe §5), so an indirect-only
//! body has no call target to start it. The `call` RVA is the precise datum;
//! the block groups sites that one start dominates, and it never invents a
//! boundary the bytes do not show.

use crate::audio::Group;
use ArgSource::{Guarded, Immediate, Register, Split};
use Group::{Bgm, Se, Voice};
use Resolution::{Fixed, Roll, VoiceBank};

/// How a site produces the `%d` of its `sound\<group>\%d.wav` form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgSource {
    /// `push imm32`: the file number is in the site's own bytes.
    Immediate,
    /// `push reg`, with `cmp reg, imm` and a guard jump past the call, so the
    /// pushing path can only run with that one value.
    Guarded,
    /// `push reg` whose value the site computes from a roll, a page word or a
    /// state word. [`TriggerSite::resolution`] carries the decoded shape.
    Register,
    /// One call fed by two paths that push different `%d` arguments.
    Split,
}

/// One page-keyed voice bank entry: the page word, the bank base and the roll
/// modulus the site applies to the draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankCase {
    /// Page/case word the site compares.
    pub page: u32,
    /// First file number of the page's voice bank.
    pub base: u32,
    /// `rand() % modulus` draw that selects the offset inside the bank.
    pub modulus: u32,
}

/// Which page word a bank site reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageWord {
    /// The gallery object's case word `[0xc4ceef4]` (`0x001ac1`).
    Gallery,
    /// The story object's case word `[obj+0xa8]` (`0x0399f3`).
    Story,
}

/// Where a `-100`/`-101` voiced record takes its substituted voice id from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceSource {
    /// The scene character word `[0xc4bcfec]` (`0x01ec81`).
    Character,
    /// The current speaker's record word `[0xc4bc580 + 0xa0 * speaker]`
    /// (`0x038eca`).
    Speaker,
}

/// How one site's own instructions produce its file number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// The `%d` is an immediate (or a guarded register proven to hold one):
    /// the site always plays that file.
    Fixed(u32),
    /// The `%d` is `base + rand() % modulus`.
    Roll {
        /// Lowest file number of the roll.
        base: u32,
        /// `rand() % modulus`.
        modulus: u32,
    },
    /// A page guard picks either one fixed file or a roll.
    Split {
        /// Which page word the guard reads.
        page: PageWord,
        /// Pages that take the roll path; every other page takes `first`.
        pages: &'static [u32],
        /// The fixed file number of the non-roll path.
        first: u32,
        /// Lowest file number of the roll path.
        base: u32,
        /// `rand() % modulus` of the roll path.
        modulus: u32,
    },
    /// A page word selects a voice bank and a roll fills the offset.
    VoiceBank {
        /// Which page word the site reads.
        page: PageWord,
        /// The offset for a page outside the bank; `None` plays nothing.
        fallback: Option<(u32, u32)>,
    },
    /// The record's voice word, with one negative sentinel replaced by a
    /// mapped record id.
    Voice {
        /// The sentinel the site compares (`-100` or `-101`).
        sentinel: i32,
        /// Sentinel value to file number; an unmapped value plays nothing.
        map: &'static [(u32, u32)],
        /// Where the mapped word comes from.
        source: VoiceSource,
    },
}

/// The per-page voice banks both bank sites share (`0x17a9`–`0x1a1e` and
/// `0x3967b`–`0x399b4` are the same case table).
///
/// Each row is a page the site dispatches; a page not listed plays nothing
/// (the native bodies return before the format call).
pub const VOICE_BANK: &[BankCase] = &[
    BankCase { page: 0x16, base: 0x96, modulus: 5 },
    BankCase { page: 0x17, base: 0x96, modulus: 5 },
    BankCase { page: 0x18, base: 0x96, modulus: 10 },
    BankCase { page: 0x1a, base: 0x96, modulus: 10 },
    BankCase { page: 0x1b, base: 0x96, modulus: 10 },
    BankCase { page: 0x1c, base: 0x96, modulus: 10 },
    BankCase { page: 0x1d, base: 0x96, modulus: 2 },
    BankCase { page: 0x20, base: 0x96, modulus: 10 },
    BankCase { page: 0x22, base: 0x96, modulus: 10 },
    BankCase { page: 0x21, base: 0x9B, modulus: 5 },
    BankCase { page: 0x29, base: 0x12C, modulus: 2 },
    BankCase { page: 0x2B, base: 0x12C, modulus: 5 },
    BankCase { page: 0x2C, base: 0x12C, modulus: 10 },
    BankCase { page: 0x2E, base: 0x12C, modulus: 10 },
    BankCase { page: 0x2F, base: 0x12C, modulus: 10 },
    BankCase { page: 0x3D, base: 0x1F4, modulus: 2 },
    BankCase { page: 0x42, base: 0x1F4, modulus: 10 },
    BankCase { page: 0x43, base: 0x1F4, modulus: 10 },
    BankCase { page: 0x44, base: 0x1F4, modulus: 10 },
    BankCase { page: 0x40, base: 0x1F0, modulus: 5 },
    BankCase { page: 0x51, base: 0x2BC, modulus: 2 },
    BankCase { page: 0x53, base: 0x2BC, modulus: 10 },
    BankCase { page: 0x56, base: 0x2BC, modulus: 10 },
    BankCase { page: 0x58, base: 0x2BC, modulus: 10 },
    BankCase { page: 0x66, base: 0x3C0, modulus: 5 },
    BankCase { page: 0x67, base: 0x3B6, modulus: 5 },
    BankCase { page: 0x68, base: 0x3B6, modulus: 10 },
    BankCase { page: 0x6A, base: 0x3B6, modulus: 10 },
    BankCase { page: 0x6D, base: 0x3B6, modulus: 10 },
    BankCase { page: 0x6E, base: 0x3B6, modulus: 10 },
    BankCase { page: 0x6F, base: 0x3B6, modulus: 2 },
    BankCase { page: 0x7A, base: 0x438, modulus: 2 },
    BankCase { page: 0x7C, base: 0x438, modulus: 10 },
    BankCase { page: 0x7E, base: 0x438, modulus: 10 },
    BankCase { page: 0x7F, base: 0x438, modulus: 10 },
    BankCase { page: 0x8E, base: 0x497, modulus: 5 },
    BankCase { page: 0x8F, base: 0x49C, modulus: 10 },
    BankCase { page: 0xD4, base: 0x500, modulus: 10 },
    BankCase { page: 0xD6, base: 0x500, modulus: 10 },
    BankCase { page: 0x92, base: 0x4E2, modulus: 8 },
    BankCase { page: 0x94, base: 0x4E2, modulus: 8 },
    BankCase { page: 0x95, base: 0x4E2, modulus: 8 },
    BankCase { page: 0x96, base: 0x4E2, modulus: 8 },
    BankCase { page: 0x97, base: 0x4E2, modulus: 8 },
    BankCase { page: 0x98, base: 0x4E2, modulus: 8 },
    BankCase { page: 0x99, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xBF, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xC0, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xC1, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xC2, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xC3, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xC4, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xDA, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xDD, base: 0x4E2, modulus: 8 },
    BankCase { page: 0xDE, base: 0x4E2, modulus: 8 },
];

/// The `-100` map of the scene character word (`0x1eb83`–`0x1ec38`).
pub const CHARACTER_VOICE_MAP: &[(u32, u32)] = &[(2, 0xCF), (3, 0x194), (4, 0x25B), (6, 0x3EE)];
/// The `-101` map of the current speaker's record word (`0x38dba`–`0x38e87`).
pub const SPEAKER_VOICE_MAP: &[(u32, u32)] = &[(2, 0x15E), (3, 0x226), (4, 0x2EE), (6, 0x40E)];

impl Resolution {
    /// The file number this resolution names for one dispatch, or `None` when
    /// the site's own guards leave the call unplayed.
    pub fn resolve(&self, context: &crate::audio::TriggerContext) -> Option<u32> {
        match *self {
            Resolution::Fixed(index) => Some(index),
            Resolution::Roll { base, modulus } => {
                Some(base.checked_add(context.roll % modulus.max(1))?)
            }
            Resolution::Split {
                page,
                pages,
                first,
                base,
                modulus,
            } => {
                let word = match page {
                    PageWord::Gallery => context.gallery_page,
                    PageWord::Story => context.story_page,
                };
                if pages.contains(&word) {
                    Some(base.checked_add(context.roll % modulus.max(1))?)
                } else {
                    Some(first)
                }
            }
            Resolution::VoiceBank { page, fallback } => {
                let word = match page {
                    PageWord::Gallery => context.gallery_page,
                    PageWord::Story => context.story_page,
                };
                match VOICE_BANK.iter().find(|case| case.page == word) {
                    Some(case) => Some(case.base.checked_add(context.roll % case.modulus.max(1))?),
                    None => fallback.map(|(base, modulus)| {
                        base + context.roll % modulus.max(1)
                    }),
                }
            }
            Resolution::Voice {
                sentinel,
                map,
                source,
            } => {
                let voice = context.record_voice;
                if voice > 0 {
                    return Some(voice as u32);
                }
                if voice != sentinel {
                    return None;
                }
                let word = match source {
                    VoiceSource::Character => context.character,
                    VoiceSource::Speaker => context.speaker,
                };
                map.iter()
                    .find(|(key, _)| *key == word)
                    .map(|(_, id)| *id)
            }
        }
    }

    /// Whether the resolution names one file without a run-time context.
    pub const fn is_fixed(&self) -> bool {
        matches!(self, Resolution::Fixed(_))
    }
}

/// One registered trigger site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerSite {
    /// RVA of the `call` into the WAV loader (`0x6e60`).
    pub call: u32,
    /// Start of the block that contains the call ([`ArgSource`] rules above).
    pub block: u32,
    /// Group proven by the path form this site formats through.
    pub group: Group,
    /// Where the `%d` argument comes from.
    pub source: ArgSource,
    /// The recovered shape of the `%d` (immediate, roll, bank or voice word).
    pub resolution: Resolution,
}

impl TriggerSite {
    /// The file this site plays without a run-time context, when the
    /// resolution is static.
    pub fn dispatched(&self) -> Option<(Group, u32)> {
        match self.resolution {
            Resolution::Fixed(index) => Some((self.group, index)),
            _ => None,
        }
    }

    /// The resolved file for one dispatch, or `None` when the site's guards
    /// leave the call unplayed.
    pub fn resolve(&self, context: &crate::audio::TriggerContext) -> Option<(Group, u32)> {
        self.resolution
            .resolve(context)
            .map(|index| (self.group, index))
    }
}

const fn site(
    call: u32,
    block: u32,
    group: Group,
    source: ArgSource,
    resolution: Resolution,
) -> TriggerSite {
    TriggerSite {
        call,
        block,
        group,
        source,
        resolution,
    }
}

/// Every loader call, in ascending RVA order.
pub const TRIGGERS: [TriggerSite; crate::audio::TRIGGER_SITE_COUNT] = [
    site(0x001731, 0x001240, Se, Register, Roll { base: 0x14, modulus: 5 }),
    site(0x001ac1, 0x001240, Voice, Register, VoiceBank { page: PageWord::Gallery, fallback: None }),
    site(0x001d2a, 0x001240, Se, Immediate, Fixed(1)),
    site(0x001e23, 0x001240, Se, Immediate, Fixed(1)),
    site(0x001ef6, 0x001240, Se, Immediate, Fixed(1)),
    site(0x00202a, 0x001240, Se, Immediate, Fixed(1)),
    site(0x002585, 0x001240, Se, Immediate, Fixed(2)),
    site(0x002b9c, 0x001240, Se, Immediate, Fixed(1)),
    site(0x002d6d, 0x001240, Se, Immediate, Fixed(19)),
    site(0x00320a, 0x001240, Se, Immediate, Fixed(19)),
    site(0x0032cd, 0x001240, Se, Immediate, Fixed(2)),
    site(0x0034b1, 0x001240, Se, Split, Resolution::Split { page: PageWord::Gallery, pages: &[0xde], first: 0x13, base: 0x14, modulus: 5 }),
    site(0x007b3a, 0x007990, Bgm, Immediate, Fixed(1)),
    site(0x0081da, 0x008100, Bgm, Immediate, Fixed(2)),
    site(0x008271, 0x008100, Bgm, Immediate, Fixed(5)),
    site(0x009924, 0x008100, Bgm, Immediate, Fixed(9)),
    site(0x009dc7, 0x008100, Se, Immediate, Fixed(9)),
    site(0x009ee2, 0x008100, Bgm, Immediate, Fixed(9)),
    site(0x00a9f2, 0x00a0c0, Se, Immediate, Fixed(1)),
    site(0x00aa8b, 0x00a0c0, Se, Immediate, Fixed(3)),
    site(0x00c11f, 0x00c060, Se, Immediate, Fixed(1)),
    site(0x00c1ab, 0x00c060, Se, Immediate, Fixed(1)),
    site(0x00c29b, 0x00c060, Se, Immediate, Fixed(1)),
    site(0x00c58d, 0x00c060, Se, Immediate, Fixed(1)),
    site(0x00c69b, 0x00c060, Se, Immediate, Fixed(1)),
    site(0x00c78d, 0x00c060, Se, Immediate, Fixed(1)),
    site(0x00c9ec, 0x00c940, Se, Immediate, Fixed(1)),
    site(0x00cba9, 0x00c940, Se, Immediate, Fixed(1)),
    site(0x00ce88, 0x00c940, Se, Immediate, Fixed(13)),
    site(0x00cf32, 0x00c940, Se, Immediate, Fixed(1)),
    site(0x00d0dd, 0x00d050, Se, Immediate, Fixed(9)),
    site(0x00d1e7, 0x00d050, Se, Immediate, Fixed(1)),
    site(0x00d38f, 0x00d230, Se, Immediate, Fixed(10)),
    site(0x00d423, 0x00d230, Se, Immediate, Fixed(1)),
    site(0x00d517, 0x00d480, Se, Immediate, Fixed(16)),
    site(0x00d768, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00d980, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00dabb, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00db84, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00dc57, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00dd7a, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00de6f, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00df91, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00e120, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00e281, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00e385, 0x00d480, Se, Immediate, Fixed(1)),
    site(0x00e4ee, 0x00d480, Se, Immediate, Fixed(15)),
    site(0x012fe8, 0x0120a0, Se, Immediate, Fixed(1)),
    site(0x01309f, 0x0120a0, Se, Immediate, Fixed(1)),
    site(0x01318a, 0x0120a0, Se, Immediate, Fixed(1)),
    site(0x013210, 0x0120a0, Se, Immediate, Fixed(2)),
    site(0x013f8a, 0x013d70, Se, Immediate, Fixed(1)),
    site(0x0140bc, 0x013d70, Se, Immediate, Fixed(1)),
    site(0x014106, 0x013d70, Se, Immediate, Fixed(3)),
    site(0x0141d7, 0x013d70, Se, Immediate, Fixed(1)),
    site(0x0142e2, 0x013d70, Se, Immediate, Fixed(1)),
    site(0x014450, 0x013d70, Se, Immediate, Fixed(2)),
    site(0x015320, 0x015280, Se, Immediate, Fixed(1)),
    site(0x015426, 0x015280, Se, Immediate, Fixed(1)),
    site(0x015509, 0x015280, Se, Immediate, Fixed(2)),
    site(0x01563e, 0x015280, Se, Register, Fixed(1)),
    site(0x0156d0, 0x015280, Se, Register, Fixed(1)),
    site(0x015764, 0x015280, Se, Immediate, Fixed(2)),
    site(0x01647e, 0x016380, Se, Immediate, Fixed(1)),
    site(0x01682e, 0x016380, Se, Immediate, Fixed(3)),
    site(0x0168f1, 0x016380, Se, Immediate, Fixed(2)),
    site(0x01743c, 0x016a90, Se, Immediate, Fixed(1)),
    site(0x018ebc, 0x018db0, Se, Immediate, Fixed(1)),
    site(0x018f2c, 0x018db0, Se, Guarded, Fixed(1)),
    site(0x018fb2, 0x018db0, Se, Immediate, Fixed(1)),
    site(0x0190b3, 0x018db0, Se, Immediate, Fixed(1)),
    site(0x01913a, 0x018db0, Se, Immediate, Fixed(1)),
    site(0x0192a7, 0x018db0, Se, Immediate, Fixed(1)),
    site(0x01935c, 0x018db0, Se, Immediate, Fixed(1)),
    site(0x019481, 0x018db0, Se, Immediate, Fixed(2)),
    site(0x01a465, 0x01a2f0, Se, Immediate, Fixed(3)),
    site(0x01a4a0, 0x01a2f0, Se, Immediate, Fixed(1)),
    site(0x01a587, 0x01a2f0, Se, Immediate, Fixed(3)),
    site(0x01a5d1, 0x01a2f0, Se, Immediate, Fixed(1)),
    site(0x01a675, 0x01a2f0, Se, Immediate, Fixed(3)),
    site(0x01b3d5, 0x01b190, Se, Immediate, Fixed(1)),
    site(0x01b47c, 0x01b190, Se, Immediate, Fixed(1)),
    site(0x01b5be, 0x01b190, Se, Immediate, Fixed(1)),
    site(0x01b664, 0x01b190, Se, Immediate, Fixed(1)),
    site(0x01b7a7, 0x01b190, Se, Immediate, Fixed(3)),
    site(0x01b7d3, 0x01b190, Se, Immediate, Fixed(5)),
    site(0x01b98e, 0x01b190, Se, Immediate, Fixed(2)),
    site(0x01ba33, 0x01b190, Se, Immediate, Fixed(2)),
    site(0x01d195, 0x01baa0, Se, Immediate, Fixed(1)),
    site(0x01d274, 0x01baa0, Se, Immediate, Fixed(1)),
    site(0x01d6cf, 0x01baa0, Se, Immediate, Fixed(2)),
    site(0x01ec81, 0x01eb40, Voice, Register, Resolution::Voice { sentinel: -100, map: CHARACTER_VOICE_MAP, source: VoiceSource::Character }),
    site(0x01f6ea, 0x01f210, Se, Immediate, Fixed(9)),
    site(0x01f769, 0x01f210, Se, Immediate, Fixed(9)),
    site(0x01f842, 0x01f210, Se, Immediate, Fixed(3)),
    site(0x01f8de, 0x01f210, Se, Immediate, Fixed(2)),
    site(0x020d49, 0x020cb0, Se, Immediate, Fixed(1)),
    site(0x02104d, 0x020cb0, Se, Immediate, Fixed(1)),
    site(0x02135e, 0x020cb0, Se, Immediate, Fixed(1)),
    site(0x022b89, 0x022b10, Se, Immediate, Fixed(17)),
    site(0x022c44, 0x022b10, Se, Immediate, Fixed(18)),
    site(0x022cff, 0x022b10, Se, Immediate, Fixed(3)),
    site(0x022fbb, 0x022b10, Se, Immediate, Fixed(1)),
    site(0x023977, 0x023890, Se, Immediate, Fixed(1)),
    site(0x023a59, 0x023890, Se, Immediate, Fixed(1)),
    site(0x023d56, 0x023890, Se, Immediate, Fixed(1)),
    site(0x023dda, 0x023890, Se, Immediate, Fixed(2)),
    site(0x023f30, 0x023890, Se, Immediate, Fixed(1)),
    site(0x023f84, 0x023890, Se, Immediate, Fixed(1)),
    site(0x023fbe, 0x023890, Se, Immediate, Fixed(8)),
    site(0x023ffc, 0x023890, Se, Guarded, Fixed(1)),
    site(0x024101, 0x023890, Se, Immediate, Fixed(1)),
    site(0x02421b, 0x023890, Se, Immediate, Fixed(2)),
    site(0x025e57, 0x025b20, Bgm, Immediate, Fixed(2)),
    site(0x026f77, 0x026c00, Bgm, Immediate, Fixed(9)),
    site(0x02700d, 0x026c00, Bgm, Immediate, Fixed(9)),
    site(0x0270b6, 0x026c00, Bgm, Immediate, Fixed(9)),
    site(0x027221, 0x026c00, Bgm, Immediate, Fixed(5)),
    site(0x0272f0, 0x026c00, Bgm, Immediate, Fixed(5)),
    site(0x0273c2, 0x026c00, Bgm, Immediate, Fixed(6)),
    site(0x027497, 0x026c00, Bgm, Immediate, Fixed(8)),
    site(0x0276b1, 0x026c00, Bgm, Immediate, Fixed(9)),
    site(0x028278, 0x027d70, Se, Immediate, Fixed(6)),
    site(0x029392, 0x029300, Se, Immediate, Fixed(11)),
    site(0x029a49, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x029ce2, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x029db5, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x029e7b, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x029f47, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x02a045, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x02a088, 0x0299c0, Se, Immediate, Fixed(1)),
    site(0x02a180, 0x02a0d0, Se, Immediate, Fixed(1)),
    site(0x02a377, 0x02a0d0, Se, Immediate, Fixed(1)),
    site(0x02a50d, 0x02a3f0, Se, Immediate, Fixed(1)),
    site(0x02a60a, 0x02a3f0, Se, Immediate, Fixed(3)),
    site(0x02a652, 0x02a3f0, Se, Immediate, Fixed(3)),
    site(0x02a696, 0x02a3f0, Se, Immediate, Fixed(1)),
    site(0x02a7e3, 0x02a3f0, Bgm, Immediate, Fixed(7)),
    site(0x02af68, 0x02a3f0, Se, Immediate, Fixed(1)),
    site(0x02b49f, 0x02b200, Se, Immediate, Fixed(1)),
    site(0x02b628, 0x02b200, Se, Immediate, Fixed(12)),
    site(0x02ed22, 0x02ec50, Se, Immediate, Fixed(1)),
    site(0x02ef10, 0x02ec50, Se, Immediate, Fixed(1)),
    site(0x02ef56, 0x02ec50, Se, Guarded, Fixed(1)),
    site(0x02ef9e, 0x02ec50, Voice, Immediate, Fixed(1)),
    site(0x02f175, 0x02ec50, Se, Guarded, Fixed(1)),
    site(0x02f1d7, 0x02ec50, Voice, Immediate, Fixed(1)),
    site(0x02f39e, 0x02ec50, Se, Immediate, Fixed(1)),
    site(0x02f4cc, 0x02ec50, Se, Immediate, Fixed(1)),
    site(0x02f5f1, 0x02ec50, Se, Immediate, Fixed(2)),
    site(0x02f656, 0x02ec50, Se, Immediate, Fixed(2)),
    site(0x0315e9, 0x0315a0, Se, Immediate, Fixed(7)),
    site(0x03166d, 0x0315a0, Se, Immediate, Fixed(6)),
    site(0x031ce6, 0x0315a0, Se, Immediate, Fixed(15)),
    site(0x033ab6, 0x0315a0, Bgm, Immediate, Fixed(8)),
    site(0x036a6d, 0x0315a0, Bgm, Immediate, Fixed(10)),
    site(0x037c26, 0x036bd0, Se, Immediate, Fixed(3)),
    site(0x037fb9, 0x036bd0, Se, Immediate, Fixed(25)),
    site(0x0380b6, 0x036bd0, Se, Immediate, Fixed(2)),
    site(0x0388f3, 0x036bd0, Se, Immediate, Fixed(3)),
    site(0x038d8d, 0x036bd0, Se, Immediate, Fixed(6)),
    site(0x038eca, 0x036bd0, Voice, Register, Resolution::Voice { sentinel: -101, map: SPEAKER_VOICE_MAP, source: VoiceSource::Speaker }),
    site(0x038fc4, 0x036bd0, Voice, Immediate, Fixed(123)),
    site(0x039600, 0x039130, Se, Register, Roll { base: 0x14, modulus: 5 }),
    site(0x0399f3, 0x039130, Voice, Register, VoiceBank { page: PageWord::Story, fallback: None }),
    site(0x039e0d, 0x039a20, Se, Register, Resolution::Split { page: PageWord::Story, pages: &[0x6d, 0xde], first: 0x13, base: 0x14, modulus: 5 }),
    site(0x03a2cd, 0x039a20, Se, Immediate, Fixed(1)),
    site(0x03a469, 0x039a20, Se, Immediate, Fixed(1)),
    site(0x03b9fc, 0x03b120, Bgm, Immediate, Fixed(9)),
    site(0x041048, 0x040ed0, Se, Immediate, Fixed(0)),
    site(0x04108e, 0x040ed0, Voice, Immediate, Fixed(0)),
    site(0x04162b, 0x041540, Se, Immediate, Fixed(17)),
    site(0x0417db, 0x041540, Se, Immediate, Fixed(1)),
    site(0x041878, 0x041540, Se, Immediate, Fixed(2)),
    site(0x043fbf, 0x043f00, Se, Immediate, Fixed(1)),
    site(0x044243, 0x043f00, Se, Immediate, Fixed(2)),
    site(0x045ca9, 0x045be0, Se, Immediate, Fixed(1)),
    site(0x046222, 0x045be0, Se, Immediate, Fixed(8)),
    site(0x046378, 0x045be0, Se, Immediate, Fixed(8)),
    site(0x04687f, 0x045be0, Se, Immediate, Fixed(2)),
    site(0x0469b0, 0x0468c0, Se, Immediate, Fixed(1)),
    site(0x046b5b, 0x0468c0, Bgm, Immediate, Fixed(5)),
    site(0x046bfd, 0x0468c0, Bgm, Immediate, Fixed(5)),
    site(0x047335, 0x0468c0, Se, Immediate, Fixed(1)),
    site(0x04748d, 0x0468c0, Se, Immediate, Fixed(1)),
    site(0x0475aa, 0x0468c0, Se, Immediate, Fixed(1)),
];

/// The row whose `call` is exactly `call`.
///
/// The table is sorted, so a miss is a site the profile does not have, not a
/// row this build forgot.
pub fn row(call: u32) -> Option<&'static TriggerSite> {
    TRIGGERS
        .binary_search_by_key(&call, |site| site.call)
        .ok()
        .map(|at| &TRIGGERS[at])
}

/// The ten rows whose `%d` is not a `push imm32`: nine `push reg` sites plus
/// the one call fed by two paths, ascending by `call`.
///
/// Two of them (`0x1563e`, `0x156d0`) resolve to one file because a dominating
/// guard pins the register; the other eight read a run-time word and need
/// [`crate::audio::TriggerContext`]. All ten carry a [`Resolution`] and
/// `crate::audio::trigger_with` dispatches them.
pub fn dynamic() -> impl Iterator<Item = &'static TriggerSite> {
    TRIGGERS
        .iter()
        .filter(|site| !matches!(site.source, ArgSource::Immediate | ArgSource::Guarded))
}
