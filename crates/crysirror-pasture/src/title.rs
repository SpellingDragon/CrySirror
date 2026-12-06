// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Title screen, its five-item menu and the DATA slot list (`0x44290`,
//! `0x443f00`–`0x4440dc`, `0x24270`).
//!
//! Evidence (static read of the installed binary; the program is never
//! executed). Code addresses below are quoted as the design freezes them:
//!
//! * `pic\title.tad` is the literal at RVA `0x76348` (`0x45161`/`0x45166` load
//!   it into the object at `0x4a4000`). The container carries 8 segments
//!   (`8 q371401 …`), decoded per segment by [`crate::image`]; the port never
//!   copies one into the repository.
//! * The title frame `0x44290` draws segment 0 across the NDC quad
//!   (`-1..1` both axes, `0x44321`), segment 1 at the quad
//!   `0x76808`/`0x769d8`/`0x76a2c`/`0x76878` = client
//!   `858..1196 x 84..190` (`0x443ac`), and the five bars (`0x445d5` selected /
//!   `0x44684` unselected), each segment `3 + i` at x
//!   `0x76830`/`0x76a14` = client `882..1172`.
//! * A bar's centre is `238 + 85i` (`0x476d48`, `0x476c00`); the selected item
//!   gets a second draw of the same segment, a 26-px strip centred at
//!   `254 + 85i` (`0x76d68`, half-height `0x76b18` = 13), on top of the
//!   normal bar. The 1-based selection compare is `cmp [0xc4cf5a0], i+1` at
//!   `0x4451d`; a pointer hit stores `i+1` (`0x443f92`).
//! * The hit loop `0x43f30`–`0x4440dc` tests `x in [0x76fe8, 0x7707c]` =
//!   `[902, 1152]` and `y` within `+/-0x76b54` = `+/-30` of the bar centre,
//!   both bounds inclusive (`comiss`/`jb`).
//! * Click dispatch (`0x443fcf`–`0x4440fe`): item 0 starts through the
//!   controller `0x408100` (state 2 / target 1 / destination 0); item 1 opens
//!   the DATA list in load mode (`0xc4bde84 = 1`); item 2 enters the gallery
//!   (destination 2); item 3 the settings screen (menu state 4); item 4 calls
//!   `exit(0)` (`IAT 0x44c180`). The item labels are the bar textures, so no
//!   text is stored here: an item exists only by its index and effect.
//! * The DATA list `0x24270` shows the 21 `0xC18` records of `system\save.dat`
//!   (`0xFDF8 @ 0x40f56`): record `+8` is the day (`0x424e3d`), day `0` prints
//!   `-NO DATA-` (RVA `0x50924`, `0x25545`), a non-zero day prints `DAY   %d`
//!   (RVA `0x50910`, `0x424e81`). The label builder picks
//!   `DATA  %d  -AUTOSAVE-` (RVA `0x508d0`) when the slot number is `0` and
//!   `DATA  %d` (RVA `0x508fc`) otherwise (`0x424b95`–`0x424ba7`), so record 0
//!   is the autosave slot. The return button is `[80, 200] x [620, 670]`
//!   (`0x476bf0`/`0x476cec`/`0x476f0c`/`0x476f50`, `0x4441d8`); its click clears
//!   the menu state and the selection (`0x44424f`/`0x444256`).
//! * In load mode an empty record is not loadable (`cmp [0xc4bde84],1` /
//!   `jle 0x423b09` at `0x423a2d`–`0x423a38`). The occupied-slot overwrite
//!   confirmation and the per-row list geometry stay unrecovered and fail by
//!   name / are left to the UI layer instead of being invented.

use anyhow::{bail, Result};
use crysirror_core::{
    service::HostServices,
    state::{ClientId, Color, Rect},
};

use crate::{
    render::{NativeDraw, Scene},
    rules,
    save::{self, SaveBlob, Slot},
};

/// RVA of the `pic\title.tad` literal the title screens load (`0x45161`).
pub const SITE: u32 = 0x76348;

/// Logical canvas: the native `RECT {0,0,1280,720}` (`0x776f0`).
pub const CANVAS: Rect = Rect {
    x: 0,
    y: 0,
    width: 1280,
    height: 720,
};

/// The background segment, drawn across [`CANVAS`] (`0x44321`).
pub const BACKGROUND_SEGMENT: usize = 0;
/// The logo segment (`0x443ac`), drawn at [`LOGO_BOX`].
pub const LOGO_SEGMENT: usize = 1;
/// The five menu bars, one per item (`0x445d5`/`0x44684`, `3 + i`). Segment 2
/// is the DATA screen's 290x26 highlight strip (`0x4447ab` when the list hover
/// state `0xc4cf5a8` is 1); the DATA row geometry is not recovered, so the
/// title frame does not draw it.
pub const MENU_SEGMENTS: [usize; 5] = [3, 4, 5, 6, 7];

/// Items in the title menu (`cmp edi, 5` at `0x4440d9`).
pub const MENU_ITEMS: usize = 5;
/// Left edge of the menu hit rectangle (`0x476fe8` = 902.0).
pub const MENU_HIT_LEFT: i32 = 902;
/// Right edge of the menu hit rectangle (`0x47707c` = 1152.0).
pub const MENU_HIT_RIGHT: i32 = 1152;
/// Centre of the first unselected bar (`0x476d48` = 238.0).
pub const MENU_Y: i32 = 238;
/// Centre of the selected strip (`0x476d68` = 254.0).
pub const MENU_SELECTED_Y: i32 = 254;
/// Distance between two bar centres (`0x476c00` = 85.0).
pub const MENU_STEP: i32 = 85;
/// Half-height of the hit rectangle and of a bar (`0x476b54` = 30.0).
pub const MENU_HALF_HEIGHT: i32 = 30;
/// Left edge of a bar's draw quad (`0x76830` = 0.378125 NDC = 882 px).
pub const MENU_QUAD_LEFT: i32 = 882;
/// Right edge of a bar's draw quad (`0x76a14` = 0.83125 NDC = 1172 px).
pub const MENU_QUAD_RIGHT: i32 = 1172;
/// Half-height of the selected strip (`0x76b18` = 13.0).
pub const MENU_STRIP_HALF: i32 = 13;

/// Destination of the logo segment: the native quad `0x76808`/`0x769d8` x
/// `0x76a2c`/`0x76878` converted through the `1280x720` NDC mapping; it is
/// exactly the segment's own 338x106 extent.
pub const LOGO_BOX: Rect = Rect {
    x: 858,
    y: 84,
    width: 338,
    height: 106,
};

/// Straight-alpha white: the pixel shader's `color` factor for the title
/// segments (the recovered draws set no tint).
pub const TINT: Color = Color([255, 255, 255, 255]);

/// Text an empty DATA record shows (RVA `0x50924`).
pub const NO_DATA: &str = "-NO DATA-";

/// The DATA screen's return button (`[80, 200] x [620, 670]`).
pub const RETURN_BOX: Rect = Rect {
    x: 80,
    y: 620,
    width: 120,
    height: 50,
};

/// Rows of the DATA list: the 21 `0xC18` records of `save.dat`.
pub const SLOT_ROWS: usize = save::SAVE_DAT_SLOTS;
/// The record whose label is `DATA  %d  -AUTOSAVE-` (`0x424b95`: slot 0).
pub const AUTOSAVE_ROW: usize = 0;

/// One of the five title items, in native order.
///
/// The label is the segment texture ([`MENU_SEGMENTS`]); the variant names only
/// the effect the click dispatch carries out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleItem {
    /// Item 0: start through the controller (`0x408100`, destination 0).
    Start,
    /// Item 1: the DATA list in load mode (`0x444004`).
    Data,
    /// Item 2: the gallery (destination 2; screen stays `Open`).
    Gallery,
    /// Item 3: the settings screen (menu state 4; stays `Open`).
    Settings,
    /// Item 4: `exit(0)` (`0x4440fe`).
    Quit,
}

impl TitleItem {
    /// Items in native order.
    pub const ALL: [TitleItem; MENU_ITEMS] =
        [TitleItem::Start, TitleItem::Data, TitleItem::Gallery, TitleItem::Settings, TitleItem::Quit];

    /// Native 0-based item index.
    pub const fn index(self) -> usize {
        match self {
            TitleItem::Start => 0,
            TitleItem::Data => 1,
            TitleItem::Gallery => 2,
            TitleItem::Settings => 3,
            TitleItem::Quit => 4,
        }
    }

    /// Resolve one dispatcher index; an index the loop never produces fails by
    /// name instead of mapping to an invented item.
    pub fn from_index(index: usize) -> Result<Self> {
        Self::ALL.get(index).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture title menu item {index} has no dispatch: the loop at \
                 0x43f30..0x4440dc runs items 0..{MENU_ITEMS} and the 1-based \
                 selection compare at 0x4451d stores `i+1`"
            )
        })
    }
}

/// The title menu object (`0xc4cf5a0`): the 1-based selected index.
///
/// The native object is 16 bytes (`movups` clear at `0x4081ff`), but the only
/// field the title frame reads is `+0`, the selection; the port keeps just it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TitleScreen {
    selected: u32,
}

impl TitleScreen {
    /// Nothing selected: the state the title object is cleared to (`0x407190`,
    /// called at `0x408206`).
    pub const fn new() -> Self {
        Self { selected: 0 }
    }

    /// The 1-based selected index (`0xc4cf5a0`), 0 when nothing is selected.
    pub const fn selected(&self) -> u32 {
        self.selected
    }

    /// Clear the selection (`0x4081ff`/`0x408206`, `0x444256`).
    pub fn clear(&mut self) {
        self.selected = 0;
    }

    /// The item under a client point, 0-based; bounds are inclusive because the
    /// native loop compares with `comiss`/`jb` only.
    pub const fn hit(&self, x: i32, y: i32) -> Option<usize> {
        menu_hit(x, y)
    }

    /// The hover arm: a hit stores `i + 1` (`0x443f92`), a miss keeps the
    /// previous selection.
    pub fn hover(&mut self, x: i32, y: i32) -> Option<usize> {
        let index = self.hit(x, y)?;
        self.selected = index as u32 + 1;
        Some(index)
    }

    /// The click arm (`0x443f97`–`0x4440d0`): a hit dispatches its item, an
    /// outside click does nothing.
    pub fn click(&self, x: i32, y: i32) -> Result<Option<TitleItem>> {
        match self.hit(x, y) {
            Some(index) => Ok(Some(TitleItem::from_index(index)?)),
            None => Ok(None),
        }
    }

    /// Queue the title frame: segment 0 across the canvas, segment 1 at the
    /// logo box, then each bar; the selected bar gets its `254 + 85i` strip
    /// (26 px tall, `0x445d5`) under the normal `238 + 85i` bar (`0x44684`).
    pub fn draw(&self, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
        self.draw_background(scene, host)?;
        for index in 0..MENU_ITEMS {
            let segment = MENU_SEGMENTS[index];
            if self.selected == index as u32 + 1 {
                draw_segment(scene, host, segment, strip(index))?;
            }
            draw_segment(scene, host, segment, bar(index))?;
        }
        Ok(())
    }

    /// Queue only the title art (segments 0 and 1). The DATA screen replaces
    /// the menu, so it keeps the background but not the clickable bars.
    pub fn draw_background(&self, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
        draw_segment(scene, host, BACKGROUND_SEGMENT, CANVAS)?;
        draw_segment(scene, host, LOGO_SEGMENT, LOGO_BOX)
    }
}

/// One menu bar's destination: the native draw quad (`882..1172`, 290 px wide)
/// centred at `238 + 85i` (`0x476d48`, `0x476c00`).
pub fn bar(index: usize) -> Rect {
    let center = MENU_Y + MENU_STEP * index as i32;
    Rect {
        x: MENU_QUAD_LEFT,
        y: center - MENU_HALF_HEIGHT,
        width: (MENU_QUAD_RIGHT - MENU_QUAD_LEFT) as u32,
        height: (MENU_HALF_HEIGHT * 2) as u32,
    }
}

/// The selected item's strip: the same quad, 26 px tall, centred at
/// `254 + 85i` (`0x76d68`, half-height `0x76b18`).
pub fn strip(index: usize) -> Rect {
    let center = MENU_SELECTED_Y + MENU_STEP * index as i32;
    Rect {
        x: MENU_QUAD_LEFT,
        y: center - MENU_STRIP_HALF,
        width: (MENU_QUAD_RIGHT - MENU_QUAD_LEFT) as u32,
        height: (MENU_STRIP_HALF * 2) as u32,
    }
}

/// The item index under a client point (`0x43f30`–`0x443f8c`), bounds
/// inclusive.
pub const fn menu_hit(x: i32, y: i32) -> Option<usize> {
    if x < MENU_HIT_LEFT || x > MENU_HIT_RIGHT {
        return None;
    }
    let mut index = 0;
    while index < MENU_ITEMS {
        let center = MENU_Y + MENU_STEP * index as i32;
        if y >= center - MENU_HALF_HEIGHT && y <= center + MENU_HALF_HEIGHT {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn draw_segment(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    segment: usize,
    dest: Rect,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::Frame {
            site: SITE,
            segment,
            dest,
            tint: TINT,
        },
    )
}

/// Which direction an open DATA list routes a click: the title entry opens the
/// load direction (`0xc4bde84 = 1` at `0x44400e`); the game-side entry, whose
/// screen is not recovered, is the save direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMode {
    /// Read a record back (`0x423ad0`).
    Load,
    /// Write the live state into a record.
    Save,
}

/// What one DATA-list click does: read or write one client-scoped slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotCommand {
    /// Read this slot and resume it.
    Load(Slot),
    /// Write the live state into this slot.
    Save(Slot),
}

/// One displayed DATA row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotRow {
    /// Native record index, 0-based (`0..21`).
    pub index: usize,
    /// The client Save slot this row addresses.
    pub slot: Slot,
    /// Day word of the record (`+8`); `None` when the record is empty.
    pub day: Option<u32>,
    /// `DATA  %d  -AUTOSAVE-` for record 0, `DATA  %d` otherwise.
    pub label: String,
    /// `DAY   %d` for an occupied record, [`NO_DATA`] for an empty one.
    pub day_text: String,
}

impl SlotRow {
    /// Whether the row carries a loadable record.
    pub const fn occupied(&self) -> bool {
        self.day.is_some()
    }
}

/// The DATA list over the 21 native records.
///
/// The port cannot read the native `save.dat` records back as state (their
/// unnamed spans are the `Open` of `SATD-pasture-save-import`), so a row is
/// occupied when the client Save slot exists and its machine snapshot carries a
/// non-zero day; that is the same day word the native list prints (`+8`).
#[derive(Clone, Debug)]
pub struct SlotList {
    rows: Vec<SlotRow>,
}

impl SlotList {
    /// Read every row from the client Save namespace. A missing slot is an
    /// empty record; a corrupt one fails by name instead of showing a
    /// plausible day.
    pub fn scan(host: &mut dyn HostServices, client: ClientId) -> Result<Self> {
        let mut rows = Vec::with_capacity(SLOT_ROWS);
        for index in 0..SLOT_ROWS {
            let slot = row_slot(index);
            let day = match save::read_slot(host, client, slot)? {
                Some(blob) => saved_day(&blob)?,
                None => 0,
            };
            let occupied = (day > 0).then_some(day);
            rows.push(SlotRow {
                index,
                slot,
                day: occupied,
                label: rules::slot_label(index as u32, index == AUTOSAVE_ROW),
                day_text: match occupied {
                    Some(day) => rules::day_label(day),
                    None => NO_DATA.to_owned(),
                },
            });
        }
        Ok(Self { rows })
    }

    /// The rows in native record order.
    pub fn rows(&self) -> &[SlotRow] {
        &self.rows
    }

    /// One row by index; an index outside the 21 records fails by name.
    pub fn row(&self, index: usize) -> Result<&SlotRow> {
        self.rows.get(index).ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture DATA row {index} outside 0..{SLOT_ROWS} (21 x 0xC18 @ 0xc4beca8)"
            )
        })
    }

    /// Route one click on a row.
    ///
    /// In load mode an empty record is not loadable and the click is ignored
    /// (`0x423a36`); in save mode an empty record is the write destination. An
    /// occupied record's overwrite confirmation (`0x423a9c`–`0x423ae8`) is not
    /// recovered, so a save over it fails by name instead of overwriting.
    pub fn click(&self, index: usize, mode: ListMode) -> Result<Option<SlotCommand>> {
        let row = self.row(index)?;
        match (mode, row.occupied()) {
            (ListMode::Load, true) => Ok(Some(SlotCommand::Load(row.slot))),
            (ListMode::Load, false) => Ok(None),
            (ListMode::Save, false) => Ok(Some(SlotCommand::Save(row.slot))),
            (ListMode::Save, true) => bail!(
                "Open: the DATA overwrite confirmation for row {index} is not recovered \
                 (0x423a9c..0x423ae8); refusing to write over an occupied record"
            ),
        }
    }

    /// Whether a client point is on the return button (`[80,200] x [620,670]`).
    pub const fn return_hit(x: i32, y: i32) -> bool {
        x >= RETURN_BOX.x
            && x <= RETURN_BOX.x + RETURN_BOX.width as i32
            && y >= RETURN_BOX.y
            && y <= RETURN_BOX.y + RETURN_BOX.height as i32
    }
}

/// The slot one record row addresses: record 0 is the autosave
/// (`0x424b95` chooses the `-AUTOSAVE-` label for slot number 0).
pub const fn row_slot(index: usize) -> Slot {
    if index == AUTOSAVE_ROW {
        Slot::Autosave
    } else {
        Slot::Numbered(index as u32)
    }
}

/// The day word of one saved slot.
///
/// A DATA slot carries the same versioned blob the day path writes
/// (`SaveBlob` with the rules port section), so the day is that section's first
/// word; `rules::port_day` applies the section's own length check.
fn saved_day(blob: &SaveBlob) -> Result<u32> {
    rules::port_day(&blob.port)
}
