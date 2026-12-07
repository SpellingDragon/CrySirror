//! The title menu's two native structures: the ground record table and the
//! `_MTaskAgsexButton` panel.
//!
//! Evidence is the 03.11 design gate (`openspec` leaf 03-aoi-adapter, §3):
//!
//! * the ground work block at `ground + 0x33a0` holds 500 rows of `0x1e8`
//!   bytes; `+0x1c8` is the name `_AoiStrcmp` compares, `+0x1d9`..`+0x1db` are
//!   three bytes clamped by `_AoiMathLimit` to `0..6`/`0..3`/`0..4`. `0x70`
//!   creates a row, `0x71` counts by name, `0x77` reads the three attributes;
//! * the `_MTaskAgsexButtonInit` panel holds `0x34`-byte entries; `EntrySp`
//!   adds a sprite entry, `DataDefault` gives an unbound slot its default
//!   data, and the poll segment dispatches the entry's bound action.
//!
//! Only the fields this leaf consumes are kept. Nothing here renders or mixes:
//! the caller submits the shared `Command::PutVisual`/`PlayAudio` family, and
//! the sprite extents come from the shared decoder's `ImageSurface`.
//!
//! Two values stay native facts without an adapter meaning:
//!
//! * which entry event plays which of the two `_MTaskAgsexButtonInit` sounds
//!   (`se003.wav`, `se004a.wav`) is not established — no sound is submitted;
//! * the panel's hit geometry lives behind a vtable (`design gate §7`) — the
//!   adapter tests the decoded extent stacked in entry order and publishes
//!   that as a model, never as the native rectangle.

use anyhow::{Result, bail, ensure};
use crysirror_core::state::Rect;

/// Rows in the native ground record table (`ground + 0x33a0`, `0x1e8` each).
pub const RECORD_SLOTS: usize = 500;
/// `_MTaskAgsexButtonEntrySp` call sites in `0x409f11`: `tit_a01`..`a05` plus
/// the seven `_AgsDebugIs()` entries. The panel materialises all of them with
/// `DataDefault`, so a slot the retail build does not fill stays a default row.
pub const PANEL_SLOTS: usize = 12;
/// `_AoiMathLimit` bounds of the three record attributes (`+0x1d9`..`+0x1db`).
pub const ATTRIBUTE_LIMITS: [(u8, u8); 3] = [(0, 6), (0, 3), (0, 4)];

/// One `0x1e8`-byte ground record, keeping the fields `0x70`/`0x71`/`0x77` use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// `+0x1c8`, compared with `_AoiStrcmp` (exact, byte-for-byte).
    pub name: String,
    /// `+0x1d9`/`+0x1da`/`+0x1db`, each clamped by `_AoiMathLimit` on write.
    pub attributes: [u8; 3],
}

/// The ground work block: the 500-row record table and the scalars the
/// `GameStart` task writes into it.
///
/// The block is the session's, not the title task's: `0x422d0e` frame 1
/// clears it at `ground+0x33a0` on a new game, the title assembly reads
/// `+0x19e`/`+0x1a1`/`+0x58`, and `0x70`/`0x71`/`0x77` act on the table. The
/// `Title` task borrows it while it runs; `vm::Machine` owns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ground {
    /// `ground + 0x19e`: zero creates the second title button (`0x409f11`).
    second_button: u8,
    /// `ground + 0x1a1`: non-zero creates the fifth title button.
    omake_button: u8,
    /// `ground + 0x58`: the scenery pair 0/1/2, derived from `+0x1ce`/`+0x1cf`.
    scenery: u8,
    /// `ground + 0x4704c`: `0x422d0e` frame 1 stores `0x0a` on a new game.
    /// No consumer is decoded in this leaf; the value is carried as written.
    at_4704c: i32,
    /// `ground + 0x47298`: the same frame stores `2`.
    at_47298: i32,
    /// `ground + 0x475fc`: the same frame stores `1`.
    at_475fc: i32,
    /// `ground + 0x3f588`: the 100-byte status message `0x81` copies
    /// (`0x423a1c` `_AoiStrncpy(..., 0x64)`).
    status: String,
    records: Vec<Record>,
}

impl Default for Ground {
    fn default() -> Self {
        // The four source bytes are save fields whose writer is not located
        // (design gate §7: carried as read, never rewritten). A boot that
        // imports no save starts them zeroed: `0x19e` creates the second
        // button, `0x1a1` suppresses the fifth, `0x58` selects scenery pair 0.
        Self {
            second_button: 0,
            omake_button: 0,
            scenery: 0,
            at_4704c: 0,
            at_47298: 0,
            at_475fc: 0,
            status: String::new(),
            records: Vec::new(),
        }
    }
}

impl Ground {
    /// `0x422d0e` frame 1 (`arg == -1`): `0x422db0` clears the `0x11114`
    /// dwords from `ground+0x33a0` — the 500-row record table and the state
    /// behind it — then stores `0x0a`/`2`/`1` at the three scalars.
    pub fn reset_for_new_game(&mut self) {
        self.records.clear();
        self.status.clear();
        self.at_4704c = 0x0a;
        self.at_47298 = 2;
        self.at_475fc = 1;
    }

    /// `ground + 0x3f588`: the 100-byte status message `0x81` copies.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// `0x423a1c`: `_AoiStrncpy(ground+0x3f588, ptr, 0x64)` — at most 100
    /// bytes. The copy stops on a character boundary so a multibyte GBK
    /// character is never split in the adapter's UTF-8 view.
    pub fn set_status(&mut self, text: &str) {
        const LIMIT: usize = 0x64;
        let mut end = text.len().min(LIMIT);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.status.clear();
        self.status.push_str(&text[..end]);
    }

    /// `ground + 0x4704c`, as `0x422d0e` frame 1 leaves it.
    pub fn at_4704c(&self) -> i32 {
        self.at_4704c
    }

    /// `ground + 0x47298`, as `0x422d0e` frame 1 leaves it.
    pub fn at_47298(&self) -> i32 {
        self.at_47298
    }

    /// `ground + 0x475fc`, as `0x422d0e` frame 1 leaves it.
    pub fn at_475fc(&self) -> i32 {
        self.at_475fc
    }
}

impl Ground {
    /// `ground+0x19e == 0`: the second title button is created.
    pub fn second_button_enabled(&self) -> bool {
        self.second_button == 0
    }

    /// `ground+0x1a1 != 0`: the fifth (omake) title button is created.
    pub fn omake_button_enabled(&self) -> bool {
        self.omake_button != 0
    }

    /// `ground+0x58`: 0/1/2, the `tit_b` pair the background and assembly
    /// segments draw.
    pub fn scenery(&self) -> u8 {
        self.scenery % 3
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// The raw work-block bytes this model keeps (`+0x19e`, `+0x1a1`, `+0x58`).
    pub(crate) fn state(&self) -> [u8; 3] {
        [self.second_button, self.omake_button, self.scenery]
    }

    /// The three `0x422d0e` scalars, in address order (`+0x4704c`,
    /// `+0x47298`, `+0x475fc`).
    pub(crate) fn scalars(&self) -> [i32; 3] {
        [self.at_4704c, self.at_47298, self.at_475fc]
    }

    /// Rebuild a snapshot's ground block; the caller bounds the record count.
    pub(crate) fn from_parts(
        state: [u8; 3],
        scalars: [i32; 3],
        status: String,
        records: Vec<Record>,
    ) -> Self {
        Self {
            second_button: state[0],
            omake_button: state[1],
            scenery: state[2],
            at_4704c: scalars[0],
            at_47298: scalars[1],
            at_475fc: scalars[2],
            status,
            records,
        }
    }

    /// `0x70`: create one row, clamping the three attributes as
    /// `_AoiMathLimit` does.
    pub fn insert(
        &mut self,
        name: String,
        raw: [i32; 3],
        opcode: u8,
        unit: u32,
        pc: usize,
    ) -> Result<usize> {
        ensure!(
            self.records.len() < RECORD_SLOTS,
            "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) creates ground record `{name}`; \
             the table holds {RECORD_SLOTS} rows and none is free"
        );
        let mut attributes = [0u8; 3];
        for (index, (slot, value)) in attributes.iter_mut().zip(raw).enumerate() {
            let (low, high) = ATTRIBUTE_LIMITS[index];
            *slot = value.clamp(i32::from(low), i32::from(high)) as u8;
        }
        self.records.push(Record { name, attributes });
        Ok(self.records.len() - 1)
    }

    /// `0x71`: rows whose name equals `name` (`_AoiStrcmp`).
    pub fn count(&self, name: &str) -> usize {
        self.records.iter().filter(|row| row.name == name).count()
    }

    /// `0x77`: the three attributes of the first row named `name`.
    pub fn attributes(&self, name: &str) -> Option<[u8; 3]> {
        self.records
            .iter()
            .find(|row| row.name == name)
            .map(|row| row.attributes)
    }
}

/// The action the poll segment (`0x40a1a9`) dispatches for a hit entry.
///
/// The five slots are `task + 0x04` .. `task + 0x14` in the design gate's
/// frozen table; the entry bound to a slot carries the native function the
/// slot calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// `+0x04` → `0x422ce0(-1)`: the `GameStart` task.
    GameStart,
    /// `+0x08` → `0x421b10(0)`: the save/load window.
    GameSave,
    /// `+0x0c` → `0x424013(0)`: the system window.
    SystemWnd,
    /// `+0x10` → `_AgsexSystemEnd`: end the session.
    SystemEnd,
    /// `+0x14` → `0x432cab`: the omake menu.
    OmkMain,
}

impl MenuAction {
    /// The `task + N` slot the poll segment reads, in native order.
    pub fn slot(self) -> u32 {
        match self {
            Self::GameStart => 0x04,
            Self::GameSave => 0x08,
            Self::SystemWnd => 0x0c,
            Self::SystemEnd => 0x10,
            Self::OmkMain => 0x14,
        }
    }

    /// Native function the slot calls (design gate §1, poll segment).
    pub fn native(self) -> &'static str {
        match self {
            Self::GameStart => "GameStart 0x422ce0",
            Self::GameSave => "GameSave 0x421b10",
            Self::SystemWnd => "SystemWnd 0x424013",
            Self::SystemEnd => "_AgsexSystemEnd",
            Self::OmkMain => "OmkMain 0x432cab",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::GameStart => "GameStart",
            Self::GameSave => "GameSave",
            Self::SystemWnd => "SystemWnd",
            Self::SystemEnd => "SystemEnd",
            Self::OmkMain => "OmkMain",
        }
    }

    /// Snapshot code (1..=5); 0 means "no action".
    pub fn code(self) -> u8 {
        match self {
            Self::GameStart => 1,
            Self::GameSave => 2,
            Self::SystemWnd => 3,
            Self::SystemEnd => 4,
            Self::OmkMain => 5,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::GameStart),
            2 => Some(Self::GameSave),
            3 => Some(Self::SystemWnd),
            4 => Some(Self::SystemEnd),
            5 => Some(Self::OmkMain),
            _ => None,
        }
    }
}

/// One `0x34`-byte panel entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiEntry {
    /// Entry index `i` the `0x4211c0(entry, i)` call binds.
    pub id: u8,
    /// Bare archive entry the `EntrySp` call added; `None` for a `DataDefault`
    /// slot the retail build does not fill.
    pub sprite: Option<String>,
    /// The dispatch slot the entry is bound to.
    pub action: Option<MenuAction>,
    /// The visual object's display bit (`+0x200`).
    pub display: bool,
    /// Decoded surface extent; the only geometry the shared decoder provides.
    pub extent: Rect,
}

/// The `_MTaskAgsexButtonInit` panel the `Title` task assembles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiPanel {
    entries: Vec<UiEntry>,
    assembled: bool,
}

impl Default for UiPanel {
    fn default() -> Self {
        Self {
            // `DataDefault`: every slot starts as an unbound default row, so
            // an index from `0x4211c0` always names a slot.
            entries: (0..PANEL_SLOTS)
                .map(|id| UiEntry {
                    id: id as u8,
                    sprite: None,
                    action: None,
                    display: false,
                    extent: Rect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                })
                .collect(),
            assembled: false,
        }
    }
}

impl UiPanel {
    pub fn entries(&self) -> &[UiEntry] {
        &self.entries
    }

    /// Entries an `EntrySp` call actually bound (the rest are `DataDefault`).
    pub fn active(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.sprite.is_some())
            .count()
    }

    /// True once the assembly segment ran; the poll segment reads the panel.
    pub fn assembled(&self) -> bool {
        self.assembled
    }

    /// `_MTaskAgsexButtonEntrySp(panel, sprite)` + `0x4211c0(entry, i)`.
    pub fn bind(&mut self, sprite: String, action: MenuAction, extent: Rect) -> Result<()> {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.sprite.is_none()) else {
            bail!("the title panel holds {PANEL_SLOTS} entries and every slot is bound");
        };
        entry.sprite = Some(sprite);
        entry.action = Some(action);
        entry.display = true;
        entry.extent = extent;
        Ok(())
    }

    pub fn mark_assembled(&mut self) {
        self.assembled = true;
    }

    /// Rebuild a snapshot's panel; the caller bounds the entry count.
    pub(crate) fn from_parts(entries: Vec<UiEntry>, assembled: bool) -> Self {
        Self { entries, assembled }
    }

    /// `_MTaskAgsexButtonRun`: the action of the entry under the pointer.
    ///
    /// The native rectangle comparison was not located (design gate §7), so
    /// the adapter tests the decoded extent stacked in entry order. A slot the
    /// retail build does not bind (`DataDefault`) never reports a hit.
    pub fn hit(&self, x: i32, y: i32) -> Option<MenuAction> {
        self.entries.iter().find_map(|entry| {
            let action = entry.action?;
            let inside = entry.display
                && x >= entry.extent.x
                && y >= entry.extent.y
                && x < entry.extent.x.saturating_add(entry.extent.width as i32)
                && y < entry.extent.y.saturating_add(entry.extent.height as i32);
            inside.then_some(action)
        })
    }
}
