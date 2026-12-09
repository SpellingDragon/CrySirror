// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The game-mode screens: the six-slot command bar and the screen-state word
//! (`0x42a0d0` update, `0x42bf10` draw, object `0xc4bdf58`).
//!
//! Evidence (static read of the installed binary; the program is never
//! executed). The game body `0x42b200` reads the shared script/game object
//! `0xc4bdf58`: `+0` script state, `+4` game screen state (`0xc4bdf5c`),
//! `+0x20` command-bar gate (`0xc4bdf78`) and `+0x30` command-bar hover
//! (`0xc4bdf88`, 1-based). The update dispatch `0x42b50a` routes state `0x14`
//! to `0x423890` (the DATA screen, with `ecx = 0xc4bde84`) and state `0x15` to
//! the settings body `0x42ec50` (design 08.19, [`crate::settings`]).
//!
//! * The command bar's update `0x42a0d0` runs while the gate word is 1 and the
//!   script state is not 1–3 (`0x42b2f9`, `0x42b2a3`); the draw `0x42bf10`
//!   tests the same gate and a zero script state (`0x42e230`, `0x42e23d`,
//!   `0x42e244`). The port's delivery bridge relaxes both gates so the save
//!   step can reach the DATA screen after the intro's first line; the README
//!   records that as a known difference until `dialogue-sequencing` lands.
//! * Hit strip: `x in [1168, 1246]` (`0x477088`/`0x4770b4`), `y` within
//!   `+/-39` (`0x476b70`) of `135 + 82i` (`0x476c74`, `0x476bf8`), both bounds
//!   inclusive (`comiss`/`jb`), for the six slots (`cmp edi, 6` @ `0x42a337`).
//!   A hit stores `i + 1` in `0xc4bdf88` (`0x42a152`).
//! * Art: `pic\menu\map.tad` (literal RVA `0x76398`, object `0x4aae40`, loaded
//!   at `0x44518e`/`0x445193`). The hovered slot gets the highlight segment 6
//!   (`push 6` @ `0x42bfef`, drawn @ `0x42c056`) at the quad x `1012..1192`
//!   (NDC `0x3f14cccd`/`0x3f5ccccd`) and `135 + 82i +/- 27.5`
//!   (`0x476b4c`); the slot icons are segments `7 + i`
//!   (`mov eax,7; add eax,esi` @ `0x42c2d8`) at x `1168..1246` (NDC
//!   `0x3f533333`/`0x3f726666`) and `135 + 82i +/- 39`. The native body
//!   substitutes the hovered icon with segment `13 + i` (`0x42c27d`), draws the
//!   per-slot alert badge segment `0x2b` (`0x42c2ea`–`0x42c40a`) and a hovered
//!   tooltip from the label table at `0x4a348c`; those three are art variants
//!   without a behaviour of their own and stay deferred (README).
//! * Click dispatch `0x42a18c`–`0x42a2c2` by hover value 1..5: slot 0 stores
//!   screen state 4 (the commission board, [`CommissionScreen`]), slot 1 state
//!   5, slot 2 state 6 (a board the port does not hold), slot 3 state 7
//!   (the skills page),
//!   slot 4 **state `0x14`** (the DATA save/load screen, store @ `0x42a2b8`)
//!   with the DATA object reset to save direction 0 (`0x42a2c2`–`0x42a324`).
//!   The sixth
//!   slot's arm sits after the six-slot loop (`cmp [esi+0x30], 6` @ `0x42a340`):
//!   a left press with hover word 6 stores **state `0x15`** (the settings
//!   screen) at `0x42a3aa` and clears the settings object's 0x4c-byte blocks
//!   (`0x42a38d`–`0x42a3d0`; design 08.19).
//! * No quick save/load exists: the window procedure polls only the three
//!   modifiers (`0x444a1a`–`0x444b9d`) and the three mouse buttons
//!   (`0x425bc1`/`0x425bf9`/`0x425c2a`); the image imports no other key-state
//!   source, so the port binds no F5/F9 key (README delivery bridge).
//! * Slot 1 stores screen state 5 (`0x42a1d1`) and the game body dispatches it
//!   to the item box body `0x415280` (`jmp 0x415280` @ `0x42b51b`). That body
//!   holds the whole screen: the twelve-cell grid hit test
//!   (`0xc4bce64`–`0xc4bcef4`), the close box, the two action buttons and the
//!   draws of the panel, the cells, the per-cell `x%d` count and the selected
//!   record's name plus its two description lines. [`ItemScreen`] ports the
//!   grid, the close paths and the draws the translation face needs.
//! * Slot 0 stores screen state 4 (`0x42a19f`, after clearing the row hover
//!   `0xc4bde78`, the word `0xc4bde7c` and the close hover `0xc4bde80`) and the
//!   game body dispatches it to the board update `0x41a370` (draw `0x41a720`).
//!   The board reads the four 16-byte commission records at `0xc4bcef0`
//!   (`cmpl $0xc4bcf30` @ `0x41a68d`): `+0` commission id 1..7, `+4` deadline
//!   day, `+8` fee gate, `+0xc` row art segment. [`CommissionScreen`] ports the
//!   four-row hit strip (`x 962..1052`, `y 193 + 81i +/- 21`), the close paths
//!   (`0x41a6f5`/`0x41a6fe`/`0x41a708`), the row click table
//!   (`0x41a4ac`–`0x41a52d`, `0x41a537`, `0x41a593`, `0x41a60d`) and the
//!   draws. The record writer is not located, so a fresh board is empty and
//!   the row action stays a named `Open` at the adapter; the expiry pass
//!   (`0x426e19`–`0x426e75`) is carried as a faithful in-place shift.

use anyhow::{Context, Result, bail};
use crysirror_core::{service::HostServices, state::{Color, Rect}};

use crate::render::{DATA_TEXT_COLOR, FormatArg, NativeDraw, Scene, TextStyle, format_site};
use crate::text::TextTable;
use crate::title::DataPointer;

/// RVA of the `pic\menu\map.tad` literal the command bar loads (`0x44518e`).
pub const SITE: u32 = 0x76398;

/// Slots on the command bar (`cmp edi,6` @ `0x42a337`; draw `cmp esi,6` @
/// `0x42c441`).
pub const ITEMS: usize = 6;
/// Left edge of the hit strip (`0x477088` = 1168.0).
pub const HIT_LEFT: i32 = 1168;
/// Right edge of the hit strip (`0x4770b4` = 1246.0).
pub const HIT_RIGHT: i32 = 1246;
/// First slot centre (`0x476c74` = 135.0). The design prose writes 115; the
/// cited constant and the drawn quads both measure 135.
pub const HIT_Y: i32 = 135;
/// Distance between two slot centres (`0x476bf8` = 82.0).
pub const STEP: i32 = 82;
/// Half-height of the hit strip and of an icon quad (`0x476b70` = 39.0).
pub const HALF_HEIGHT: i32 = 39;
/// Segment of the hovered-slot highlight (`push 6` @ `0x42bfef`).
pub const HIGHLIGHT_SEGMENT: usize = 6;
/// First slot icon segment (`7 + i` @ `0x42c2d8`).
pub const ICON_SEGMENT: usize = 7;
/// The hovered slot's icon variant segment (`13 + i` @ `0x42c27d`); deferred.
pub const HOVER_ICON_SEGMENT: usize = 0xD;
/// The per-slot alert badge segment (`push 0x2b` @ `0x42c3b4`); deferred.
pub const BADGE_SEGMENT: usize = 0x2B;

/// The highlight quad's left edge (`0x3f14cccd` NDC = 0.58125 = 1012 px).
pub const HIGHLIGHT_LEFT: i32 = 1012;
/// The highlight quad's right edge (`0x3f5ccccd` NDC = 0.8625 = 1192 px).
pub const HIGHLIGHT_RIGHT: i32 = 1192;
/// Half-height of the highlight quad (`0x476b4c` = 27.5).
pub const HIGHLIGHT_HALF: f32 = 27.5;

/// The pixel shader's colour factor: the recovered bar draws set no tint.
pub const TINT: Color = Color([255, 255, 255, 255]);

/// The game screen-state word (`0xc4bdf5c`), in the values the native
/// dispatch (`0x42b50a`) switches on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GameScreen {
    /// 0: the map default screen; the command bar is the default UI.
    #[default]
    Map,
    /// 4: the commission board (`0x41a370` update, `0x41a720` draw;
    /// [`CommissionScreen`]).
    Commission,
    /// 5: the item box (`0x415280`; [`ItemScreen`]).
    Item,
    /// `0x14`: the DATA save/load screen (`0x423890` update, `0x424270` draw).
    Data,
    /// `0x15`: the settings screen (`0x42ec50`; [`crate::settings`]).
    Settings,
}

impl GameScreen {
    /// The word the native state global holds.
    pub const fn native(self) -> u32 {
        match self {
            GameScreen::Map => 0,
            GameScreen::Commission => 4,
            GameScreen::Item => 5,
            GameScreen::Data => 0x14,
            GameScreen::Settings => 0x15,
        }
    }

    /// The state's name, for diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            GameScreen::Map => "map",
            GameScreen::Commission => "commission",
            GameScreen::Item => "item",
            GameScreen::Data => "data",
            GameScreen::Settings => "settings",
        }
    }
}

/// One of the six command-bar slots, in native order.
///
/// The slot's meaning is only its dispatch: the labels are pool segments and
/// the icons are `map.tad` art, so a variant names the click route, not a
/// screen the port has recovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandItem(usize);

impl CommandItem {
    /// Slots in native order.
    pub const ALL: [CommandItem; ITEMS] = [
        CommandItem(0),
        CommandItem(1),
        CommandItem(2),
        CommandItem(3),
        CommandItem(4),
        CommandItem(5),
    ];

    /// Native 0-based slot index.
    pub const fn index(self) -> usize {
        self.0
    }

    /// Resolve one dispatcher index; an index the six-slot loop never produces
    /// fails by name instead of mapping to an invented slot.
    pub fn from_index(index: usize) -> Result<Self> {
        Self::ALL.get(index).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture command-bar item {index} has no dispatch: the loop at \
                 0x42a0d0 runs slots 0..{ITEMS} (`cmp edi,6` @ 0x42a337) and the \
                 draw loop repeats the same count (`cmp esi,6` @ 0x42c441)"
            )
        })
    }

    /// What a click on this slot does (`0x42a18c`–`0x42a2c2`, plus the sixth
    /// slot's arm at `0x42a340`–`0x42a3d0`).
    ///
    /// Slot 0 stores screen state 4 (`0x42a19f`), the commission board
    /// [`CommissionScreen`]; slot 1 stores state 5 (`0x42a1d1`), the item box
    /// `0x415280`; slot 2 stores state 6 (its label is label-table entry 2,
    /// segment `0x75180`) and slot 3 state 7 (its label is entry 3, segment
    /// `0x75188`); both bodies are not recovered and stay the named `Open`.
    /// Slot 4 stores screen state `0x14` (the DATA save/load screen) and resets
    /// the DATA object to the save direction; slot 5 stores screen state `0x15`
    /// (the settings screen, design 08.19).
    pub fn dispatch(self) -> Result<Option<CommandDispatch>> {
        match self.0 {
            0 => Ok(Some(CommandDispatch::Commission)),
            1 => Ok(Some(CommandDispatch::Item)),
            4 => Ok(Some(CommandDispatch::Data)),
            5 => Ok(Some(CommandDispatch::Settings)),
            2 => bail!(
                "Open: the slot-2 board behind the label at segment 0x75180 is not recovered \
                 (the arm at 0x42a227 stores game screen state 6 @ 0x42a22c; the state-6 \
                 body is not read)"
            ),
            3 => bail!(
                "Open: the slot-3 page behind the label at segment 0x75188 is not recovered \
                 (the arm at 0x42a256 stores game screen state 7 @ 0x42a266; the state-7 \
                 body is not read)"
            ),
            // The six-slot loop runs slots 0..6 (`cmp edi,6` @ 0x42a337), so no
            // other index is produced.
            _ => bail!(
                "Pasture command-bar item {} has no dispatch: the loop stores hover \
                 words 1..=6 and the sixth arm tests 6 (`0x42a340`)",
                self.0
            ),
        }
    }
}

/// What a command-bar click carries out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandDispatch {
    /// Slot 0: open the commission board (`0x42a19f` stores state 4).
    Commission,
    /// Slot 1: open the item box (`0x42a1d1` stores state 5).
    Item,
    /// Slot 4: open the DATA screen in the save direction (`0x42a2b8`).
    Data,
    /// Slot 5: open the settings screen (`0x42a3aa` stores state `0x15`).
    Settings,
}

/// The command-bar object: the 1-based hover word (`0xc4bdf88`).
///
/// The native object's only field the port keeps is the hover slot; the gate
/// word `0xc4bdf78` and the script state are the delivery bridge's inputs and
/// are not carried here (README).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandBar {
    hover: u32,
}

impl CommandBar {
    /// Nothing hovered: the state the update body writes before its loop
    /// (`mov dword ptr [esi+0x30],0` @ `0x42a0e5`).
    pub const fn new() -> Self {
        Self { hover: 0 }
    }

    /// The 1-based hover slot (`0xc4bdf88`), 0 when the pointer is off the bar.
    pub const fn hover(&self) -> u32 {
        self.hover
    }

    /// Clear the hover word (the DATA close path, `0x42424d`).
    pub fn clear(&mut self) {
        self.hover = 0;
    }

    /// The slot under a client point, 0-based; bounds are inclusive because the
    /// native loop compares with `comiss`/`jb` only.
    pub const fn hit(&self, x: i32, y: i32) -> Option<usize> {
        command_hit(x, y)
    }

    /// The hover arm: a hit stores `i + 1` (`0x42a152`), a miss keeps the
    /// previous hover word.
    pub fn pointer(&mut self, x: i32, y: i32) -> Option<usize> {
        let index = self.hit(x, y)?;
        self.hover = index as u32 + 1;
        Some(index)
    }

    /// The click arm (`0x42a158`–`0x42a2c2`): a hit dispatches its slot, an
    /// outside click does nothing.
    pub fn click(&self, x: i32, y: i32) -> Result<Option<CommandItem>> {
        match self.hit(x, y) {
            Some(index) => Ok(Some(CommandItem::from_index(index)?)),
            None => Ok(None),
        }
    }

    /// Queue the bar: each slot's icon `7 + i` (`0x42c2d8`), and the hovered
    /// slot's highlight segment 6 under it (`0x42bfef`/`0x42c056`).
    pub fn draw(&self, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
        for index in 0..ITEMS {
            if self.hover == index as u32 + 1 {
                draw_segment(scene, host, HIGHLIGHT_SEGMENT, highlight(index))?;
            }
            draw_segment(scene, host, ICON_SEGMENT + index, icon(index))?;
        }
        Ok(())
    }
}

/// One slot's icon destination: the native quad x `1168..1246`, centred at
/// `135 + 82i` (`+/-39`).
pub fn icon(index: usize) -> Rect {
    let center = HIT_Y + STEP * index as i32;
    Rect {
        x: HIT_LEFT,
        y: center - HALF_HEIGHT,
        width: (HIT_RIGHT - HIT_LEFT) as u32,
        height: (HALF_HEIGHT * 2) as u32,
    }
}

/// The hovered slot's highlight destination: x `1012..1192`, centred at
/// `135 + 82i` (`+/-27.5`). The native quad corners are floats; the port
/// rounds the half-pixel edge to the client pixel grid.
pub fn highlight(index: usize) -> Rect {
    let center = (HIT_Y + STEP * index as i32) as f32;
    let top = (center - HIGHLIGHT_HALF).round();
    Rect {
        x: HIGHLIGHT_LEFT,
        y: top as i32,
        width: (HIGHLIGHT_RIGHT - HIGHLIGHT_LEFT) as u32,
        height: (HIGHLIGHT_HALF * 2.0).round() as u32,
    }
}

/// The slot index under a client point (`0x42a0f0`–`0x42a14c`), bounds
/// inclusive.
pub const fn command_hit(x: i32, y: i32) -> Option<usize> {
    if x < HIT_LEFT || x > HIT_RIGHT {
        return None;
    }
    let mut index = 0;
    while index < ITEMS {
        let center = HIT_Y + STEP * index as i32;
        if y >= center - HALF_HEIGHT && y <= center + HALF_HEIGHT {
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

// -- the item box (screen state 5, body `0x415280`) ---------------------------

/// RVA of the `pic\menu\item.tad` literal the item object `0x4aa9a8` is loaded
/// from (`0x4519d`); the item body `0x415790` writes its quads into that same
/// object, and the commission board (`0x41a720`) draws its panel, rows,
/// hover quads and close button into it as well.
pub const ITEM_SITE: u32 = 0x763BC;
/// The panel frame segment the item box draws first (`push 0` @ `0x1582c`); the
/// commission board draws the same segment into the same container (`push 0`
/// @ `0x41a7bc`).
pub const PANEL_SEGMENT: usize = 0;
/// A cell's frame segment (`push 1` @ `0x15a7e`).
pub const CELL_SEGMENT: usize = 1;
/// The hovered or selected cell's frame segment (`push 2` @ `0x15a7e`).
pub const ACTIVE_CELL_SEGMENT: usize = 2;

/// Cells in the grid: the slot array runs `0xc4bce64`–`0xc4bcef4` in 12-byte
/// records (`cmp esi,0xc4bcef4` @ `0x15477`).
pub const SLOTS: usize = 12;
/// Cells per row (`cmp ebx,6` @ `0x1546a`).
pub const COLUMNS: usize = 6;

/// First cell centre x (`0x476da8` = 295.0).
pub const CELL_X: i32 = 295;
/// Cell pitch x (`0x476c7c` = 138.0).
pub const CELL_STEP_X: i32 = 138;
/// First cell centre y (`0x476d34` = 230.0).
pub const CELL_Y: i32 = 230;
/// Cell pitch y (`0x476c50` = 117.0).
pub const CELL_STEP_Y: i32 = 117;
/// Half-width of a cell's hit box (`0x476bb4` = 58.5).
pub const CELL_HALF_X: f32 = 58.5;
/// Half-height of a cell's hit box (`0x476bd4` = 69.0).
pub const CELL_HALF_Y: f32 = 69.0;
/// Half-width of a cell's frame quad (`0x476bbc` = 61.0).
pub const FRAME_HALF_X: i32 = 61;
/// Half-height of a cell's frame quad (`0x476b9c` = 51.0).
pub const FRAME_HALF_Y: i32 = 51;

/// The close box: x `1029`..`1067` (`0x477018`/`0x47704c`), y `102`..`140`
/// (`0x476c34`/`0x476c80`), bounds inclusive like the native `comiss`/`jb`
/// chain at `0x415485`–`0x4154b9`. The commission board tests the same
/// rectangle (`0x41a6a1`–`0x41a6e0`).
pub const CLOSE_BOX: Rect = Rect {
    x: 1029,
    y: 102,
    width: 38,
    height: 38,
};

/// The panel quad. The native builds it from the NDC pair (`0x477334` = -0.71,
/// `0x4769b4` = 0.75) .. (`0x476974` = 0.71, `0x477350` = -0.73) at
/// `0x157ae`–`0x15843`, which on the 1280x720 client is (185.6, 90.0) ..
/// (1094.4, 622.8); the port rounds to the pixel grid. The commission board
/// builds its panel from the same four literals (`0x41a73e`–`0x41a7a7`).
pub const PANEL: Rect = Rect {
    x: 186,
    y: 90,
    width: 908,
    height: 533,
};

/// The screen title box (`0x477820` = `float4(258, 102, 200, 40)`).
pub const TITLE_BOX: Rect = Rect {
    x: 258,
    y: 102,
    width: 200,
    height: 40,
};
/// The title's face size (`0x41c00000` = 24.0 @ `0x1591d`).
pub const TITLE_SIZE_PX: u16 = 24;
/// The selected record's name box (`0x477d20` = `float4(235, 415, 800, 40)`).
pub const NAME_BOX: Rect = Rect {
    x: 235,
    y: 415,
    width: 800,
    height: 40,
};
/// The first description box (`0x477d30` = `float4(235, 447, 800, 40)`).
pub const DESCRIPTION_BOX: Rect = Rect {
    x: 235,
    y: 447,
    width: 800,
    height: 40,
};
/// The second description box (`0x477d40` = `float4(235, 479, 800, 40)`).
pub const EFFECT_BOX: Rect = Rect {
    x: 235,
    y: 479,
    width: 800,
    height: 40,
};
/// Face size of the name and description draws (`0x41a80000` = 21.0 @
/// `0x15e75`, `0x15ec9`, `0x15f16`).
pub const RECORD_SIZE_PX: u16 = 21;
/// Face size of the per-cell count (`0x41a00000` = 20.0 @ `0x15d23`).
pub const COUNT_SIZE_PX: u16 = 20;
/// Side of the count's text box (`0x42200000` = 40.0 @ `0x15ca2`).
pub const COUNT_BOX: u32 = 40;
/// The count box's left edge from the cell centre: `+40.0` (`0x476b74`) then
/// `-100.0` (`0x476c30`) at `0x15cac`.
pub const COUNT_OFFSET_X: i32 = -60;
/// The count box's top edge from the cell centre: `+33.0` (`0x476b5c`) then
/// `-20.0` (`0x476b30`) at `0x15cc9`.
pub const COUNT_OFFSET_Y: i32 = 13;
/// The count's cap: `cmp eax,0x63` / `push 0x63` @ `0x15cd9`.
pub const COUNT_MAX: u32 = 99;

/// Pool id of the screen title: label table entry 1 (`0x4a348c` + 8), the run
/// the native pushes at `0x1592a`.
pub const TITLE_POOL_ID: u32 = 0x75178;

/// Pool ids of the recovered item records, in table order starting at record 1
/// (the table base `0x47bb58` holds record 0 with an empty name, then one
/// 20-byte record per item: name `+0`, descriptions `+4`/`+8`, id `+0xc`,
/// price `+0x10`).
///
/// Every id is an `.rdata` run the delivery pool exports (`#seg:` keys of the
/// standard table), so the name is read at runtime and never embedded.
pub const ITEM_NAME_IDS: [u32; 11] = [
    0x4CF94, 0x4D014, 0x4D088, 0x4D0E0, 0x4D144, 0x4D1E0, 0x4D25C, 0x4D2C0, 0x4D328, 0x4D378,
    0x4D3F4,
];

/// The `wsprintfW` draw sites of the item body, in native order: the title
/// (`0x15930`), the per-cell count (`0x15d35`), the selected record's name
/// (`0x15e82`) and its two description lines (`0x15ed6`, `0x15f2a`).
pub const TITLE_TEXT_SITE: u32 = 0x15930;
/// Per-cell count draw site.
pub const COUNT_TEXT_SITE: u32 = 0x15D35;
/// Selected record name draw site.
pub const NAME_TEXT_SITE: u32 = 0x15E82;
/// First description draw site.
pub const DESCRIPTION_TEXT_SITE: u32 = 0x15ED6;
/// Second description draw site.
pub const EFFECT_TEXT_SITE: u32 = 0x15F2A;

/// The pool id of one item record's name; record `index` is 1-based like the
/// native table, and a record outside the recovered range fails by name.
pub fn item_name_id(index: usize) -> Result<u32> {
    match index.checked_sub(1).and_then(|at| ITEM_NAME_IDS.get(at)) {
        Some(id) => Ok(*id),
        None => bail!(
            "the item box requested item record {index}: the recovered table at \
             0x47bb58 runs records 1..={} and record 0 carries an empty name",
            ITEM_NAME_IDS.len()
        ),
    }
}

/// One grid cell: the item record it shows and the quantity its count prints.
///
/// The native cell record is 12 bytes (`[+0]` record index, `[+4]` quantity,
/// `[+8]` occupied word == 1); the writer of that array is the game object
/// `0xc4bce60` and is not recovered, so the screen carries the cells and the
/// caller seeds them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemSlot {
    item: Option<usize>,
    count: u32,
}

impl ItemSlot {
    /// The native record index this cell shows, `None` for an empty cell.
    pub const fn item(&self) -> Option<usize> {
        self.item
    }

    /// The quantity the cell's count prints.
    pub const fn count(&self) -> u32 {
        self.count
    }
}

/// What one item-screen tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemUpdate {
    /// The left press landed on the close box or a cell.
    pub hit: bool,
    /// The box closes: the close box, the native right-click fallback, or the
    /// port's back binding.
    pub close: bool,
}

/// The item box (`0xc4bdf5c` = 5, body `0x415280`).
///
/// The screen owns the grid cells, the hover word (`0xc4bd2ec`, 1-based) and
/// the selection word (`0xc4bd2f0`, 1-based); the entry arm `0x42a1d8` clears
/// both, which [`ItemScreen::new`] mirrors. The two action buttons
/// (`0x415601`/`0x415732`: use and cancel, both `0x476ce4`/`0x476fa8`) and the
/// alternate layout the mode word `0xc4bdf6c` != 3 selects are not part of the
/// translation face and stay deferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemScreen {
    slots: [ItemSlot; SLOTS],
    hover: u32,
    selected: u32,
    close_hover: bool,
}

impl Default for ItemScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl ItemScreen {
    /// An empty box with both words cleared (`0xc4bd2ec`/`0xc4bd2f0` = 0 @
    /// `0x42a1d8`, `0x41529a`).
    pub const fn new() -> Self {
        Self {
            slots: [ItemSlot {
                item: None,
                count: 0,
            }; SLOTS],
            hover: 0,
            selected: 0,
            close_hover: false,
        }
    }

    /// The grid cells, row-major.
    pub const fn slots(&self) -> &[ItemSlot; SLOTS] {
        &self.slots
    }

    /// The 1-based hover word (`0xc4bd2ec`), 0 when the pointer is off a cell.
    pub const fn hover(&self) -> u32 {
        self.hover
    }

    /// The 1-based selection word (`0xc4bd2f0`), 0 before the first cell click.
    pub const fn selected(&self) -> u32 {
        self.selected
    }

    /// Whether the pointer is inside the close box (`0xc4bd2f8`).
    pub const fn close_hover(&self) -> bool {
        self.close_hover
    }

    /// Place one record in one cell. A cell or a record outside the recovered
    /// table fails by name instead of drawing a blank label.
    ///
    /// The native cell order is the game object's own; the port takes the cell
    /// index explicitly so the seeding code states where each record sits.
    pub fn place(&mut self, cell: usize, item: usize, count: u32) -> Result<()> {
        if cell >= SLOTS {
            bail!(
                "the item box has no cell {cell}: the native grid runs 0..{SLOTS} \
                 (0xc4bce64-0xc4bcef4, cmp esi,0xc4bcef4 @ 0x15477)"
            );
        }
        item_name_id(item)?;
        self.slots[cell] = ItemSlot {
            item: Some(item),
            count,
        };
        Ok(())
    }

    /// Empty one cell, the state the array holds before an item is placed.
    pub fn clear(&mut self, cell: usize) -> Result<()> {
        if cell >= SLOTS {
            bail!(
                "the item box has no cell {cell}: the native grid runs 0..{SLOTS} \
                 (0xc4bce64-0xc4bcef4, cmp esi,0xc4bcef4 @ 0x15477)"
            );
        }
        self.slots[cell] = ItemSlot {
            item: None,
            count: 0,
        };
        Ok(())
    }

    /// One update tick in the native order (`0x415280`): the cell grid, the
    /// close box, the close paths, then the cell click.
    ///
    /// `back` is the port's back binding (the ESC/back key the delivery frame
    /// carries): the native closes the box on the close box, on a right press
    /// with no selection (`0x4154db`), and on the DATA-style right fallback, so
    /// the back key mirrors the right-click path rather than inventing a
    /// second screen state.
    pub fn update(&mut self, pointer: &DataPointer, back: bool) -> ItemUpdate {
        let mut update = ItemUpdate::default();
        self.hover = 0;
        if let Some(cell) = item_hit(pointer.x, pointer.y) {
            if self.slots[cell].item.is_some() {
                self.hover = cell as u32 + 1;
            }
        }
        self.close_hover = in_box(&CLOSE_BOX, pointer.x, pointer.y);
        if back {
            update.hit = true;
            update.close = true;
            return update;
        }
        if self.close_hover && pointer.left_pressed {
            update.hit = true;
            update.close = true;
            return update;
        }
        if self.hover == 0 && pointer.right_pressed {
            update.close = true;
            return update;
        }
        if pointer.left_pressed && self.hover != 0 {
            self.selected = self.hover;
            update.hit = true;
        }
        update
    }

    /// Queue the screen's frame (body `0x415790`): the panel, one frame per
    /// cell, the per-cell count, the title and the selected record's name.
    ///
    /// The name comes from the rebuilt pool by record id, so a record whose run
    /// is missing fails by name instead of drawing nothing.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        table: &TextTable,
    ) -> Result<()> {
        draw_item_frame(scene, host, PANEL_SEGMENT, PANEL)?;
        for cell in 0..SLOTS {
            let slot = self.slots[cell];
            let word = cell as u32 + 1;
            let segment = if slot.item.is_some() && (self.hover == word || self.selected == word) {
                ACTIVE_CELL_SEGMENT
            } else {
                CELL_SEGMENT
            };
            draw_item_frame(scene, host, segment, cell_frame(cell))?;
            if slot.item.is_some() && slot.count > 0 {
                let count = slot.count.min(COUNT_MAX).to_string();
                draw_item_text(
                    scene,
                    host,
                    COUNT_TEXT_SITE,
                    &format!("x{count}"),
                    count_box(cell),
                    COUNT_SIZE_PX,
                )?;
            }
        }
        let title = pool_text(table, TITLE_POOL_ID, "the item box title")?;
        draw_item_text(
            scene,
            host,
            TITLE_TEXT_SITE,
            title,
            TITLE_BOX,
            TITLE_SIZE_PX,
        )?;
        let word = if self.hover != 0 {
            self.hover
        } else {
            self.selected
        };
        if word == 0 {
            return Ok(());
        }
        let Some(item) = self.slots[(word - 1) as usize].item else {
            return Ok(());
        };
        let name = pool_text(table, item_name_id(item)?, "an item record name")?;
        draw_item_text(scene, host, NAME_TEXT_SITE, name, NAME_BOX, RECORD_SIZE_PX)
    }
}

/// The 1-based cell under a client point (`0x415382`–`0x4153f3`), bounds
/// inclusive on the half extents `58.5` x `69.0`.
pub fn item_hit(x: i32, y: i32) -> Option<usize> {
    let x = x as f32;
    let y = y as f32;
    let mut cell = 0;
    while cell < SLOTS {
        let (centre_x, centre_y) = cell_centre(cell);
        let dx = (x - centre_x).abs();
        let dy = (y - centre_y).abs();
        if dx <= CELL_HALF_X && dy <= CELL_HALF_Y {
            return Some(cell);
        }
        cell += 1;
    }
    None
}

/// The centre of one cell: `295 + 138 * column`, `230 + 117 * row`.
pub fn cell_centre(cell: usize) -> (f32, f32) {
    let column = (cell % COLUMNS) as i32;
    let row = (cell / COLUMNS) as i32;
    (
        (CELL_X + CELL_STEP_X * column) as f32,
        (CELL_Y + CELL_STEP_Y * row) as f32,
    )
}

/// One cell's frame quad: the centre `+/-61` x `+/-51` (`0x476bbc`/`0x476b9c`).
pub fn cell_frame(cell: usize) -> Rect {
    let (centre_x, centre_y) = cell_centre(cell);
    Rect {
        x: centre_x as i32 - FRAME_HALF_X,
        y: centre_y as i32 - FRAME_HALF_Y,
        width: (FRAME_HALF_X * 2) as u32,
        height: (FRAME_HALF_Y * 2) as u32,
    }
}

/// One cell's count box: the centre `-60` x `+13`, 40 x 40.
pub fn count_box(cell: usize) -> Rect {
    let (centre_x, centre_y) = cell_centre(cell);
    Rect {
        x: centre_x as i32 + COUNT_OFFSET_X,
        y: centre_y as i32 + COUNT_OFFSET_Y,
        width: COUNT_BOX,
        height: COUNT_BOX,
    }
}

/// Inclusive band test, the native `comiss`/`jb` pair.
fn in_box(box_: &Rect, x: i32, y: i32) -> bool {
    let left = box_.x;
    let top = box_.y;
    let right = box_.x + box_.width as i32;
    let bottom = box_.y + box_.height as i32;
    x >= left && x <= right && y >= top && y <= bottom
}

fn draw_item_frame(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    segment: usize,
    dest: Rect,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::Frame {
            site: ITEM_SITE,
            segment,
            dest,
            tint: TINT,
        },
    )
}

fn draw_item_text(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    site: u32,
    text: &str,
    bounds: Rect,
    size_px: u16,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::DataText {
            site,
            text,
            style: &TextStyle {
                bounds,
                size_px,
                color: DATA_TEXT_COLOR,
            },
        },
    )
}

/// Read one pool run by id. A missing id fails by name: the native reads the
/// pointer in place, so a run the rebuilt pool does not hold is a decode
/// defect, not an empty label.
fn pool_text<'a>(table: &'a TextTable, id: u32, what: &str) -> Result<&'a str> {
    table
        .get(id)
        .map(|segment| segment.text())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture {what} segment {id:#010x} is not in the rebuilt pool: the item body \
                 reads the table word at 0x47bb58 in place"
            )
        })
}

// -- the commission board (screen state 4, `0x41a370` / `0x41a720`) ----------

/// Records the board holds: the update and draw loops walk `0xc4bcef0` until
/// `0xc4bcf30` (`cmpl $0xc4bcf30,%edi` @ `0x41a68d`) and `0xc4bcf34`
/// (`cmpl $0xc4bcf34,%esi` @ `0x41b02e`).
pub const COMMISSION_ROWS: usize = 4;
/// Bytes per record: `addl $0x10,%edi` @ `0x41a689`.
pub const COMMISSION_RECORD_BYTES: usize = 0x10;

/// Left edge of a row's hit strip (`0x477008` = 962.0, `comiss` @ `0x41a3a4`).
pub const ROW_HIT_LEFT: i32 = 962;
/// Right edge of a row's hit strip (`0x477038` = 1052.0 @ `0x41a3c8`).
pub const ROW_HIT_RIGHT: i32 = 1052;
/// First row centre (`0x476cd8` = 193.0 @ `0x41a3ba`).
pub const ROW_HIT_Y: i32 = 193;
/// Row pitch (`0x476bf4` = 81.0 @ `0x41a3b2`).
pub const ROW_STEP: i32 = 81;
/// Half-height of a row's hit strip (`0x476b34` = 21.0 @ `0x41a370`).
pub const ROW_HALF: i32 = 21;

/// The empty board's marker box: `float4(440,305,400,40)` @ `0x477a70`
/// (`movaps 0x477a70` @ `0x41a8ce`), drawn with the title's 24 px face.
pub const EMPTY_BOX: Rect = Rect {
    x: 440,
    y: 305,
    width: 400,
    height: 40,
};

/// The title emblem: NDC `(-0.6921875, 0.7305555)`..`(-0.6140625,
/// 0.5916666)` (`0x47731c`/`0x4769a0`, `0x4772a4`/`0x4768d0` @
/// `0x41a7d8`–`0x41a837`), i.e. `(197, 97)..(247, 147)` on the 1280x720
/// client. It is the bar's slot-0 icon drawn from `pic\menu\map.tad`.
pub const EMBLEM: Rect = Rect {
    x: 197,
    y: 97,
    width: 50,
    height: 50,
};

/// A row's band segment in `pic\menu\item.tad` (`push 1` @ `0x41a9c9`).
pub const ROW_SEGMENT: usize = 1;
/// A hovered row's band segment (`push 6` @ `0x41ae69`).
pub const ROW_HOVER_SEGMENT: usize = 6;
/// A hovered row's chip segment over the hit strip (`push 7` @ `0x41af70`).
pub const ROW_CHIP_SEGMENT: usize = 7;
/// The close-button art (`push 0xf` @ `0x41b165`).
pub const CLOSE_SEGMENT: usize = 0xF;
/// The close-button art while the pointer is inside the box (`push 0xe` @
/// `0x41b0db`).
pub const CLOSE_HOVER_SEGMENT: usize = 0xE;

/// A row band's left edge (NDC `0x477304` = -0.6765625 @ `0x41a92c`).
pub const ROW_BAND_LEFT: i32 = 207;
/// A row band's right edge (NDC `0x476954` = 0.6765625 @ `0x41a94b`).
pub const ROW_BAND_RIGHT: i32 = 1073;
/// The band's centre y (`0x476d40` = 234.0 @ `0x41a9b2`).
pub const ROW_BAND_Y: i32 = 234;
/// Half-height of a row band (`0x476ae4` = 2.5 @ `0x41a936`).
pub const ROW_BAND_HALF: f32 = 2.5;

/// Row text left edge (`0x43848000` = 265.0 @ `0x41ab3f`).
pub const ROW_TEXT_X: i32 = 265;
/// The fee label's left edge (`0x43160000` = 150.0 @ `0x41ad00`).
pub const FEE_LABEL_X: i32 = 150;
/// The fee amount's left edge (`0x43820000` = 260.0 @ `0x41ad78`).
pub const FEE_VALUE_X: i32 = 260;
/// The execute label's left edge (`0x4462c000` = 907.0 @ `0x41afa0`).
pub const EXECUTE_X: i32 = 907;
/// Step from a row centre to its DAY line (`0x476b20` = 16.0 @ `0x41ac42`).
pub const ROW_DAY_STEP: i32 = 16;
/// Half the nominal text box (`0x476b30` = 20.0 @ `0x41ab62`).
pub const ROW_BOX_HALF: i32 = 20;
/// The execute line's centre (`0x476cd4` = 192.0 @ `0x41af8c`).
pub const EXECUTE_Y: i32 = 192;

/// Pool id of the screen title: label-table entry 0 (`0x4a348c` + 0, the word
/// the body pushes at `0x41a8ba`; the entry points at `0x475170`).
pub const COMMISSION_TITLE_ID: u32 = 0x75170;
/// Pool id of the empty-board marker (`[0x4a31bc]` = `0x475224`, pushed @
/// `0x41a916`). The run is one unit, below the pool's two-unit admission, so
/// the draw reads it in place.
pub const COMMISSION_EMPTY_ID: u32 = 0x75224;
/// Pool id of the DAY template (`[0x4a31c4]` = `0x475230`, pushed @ `0x41ac68`).
pub const COMMISSION_DAY_ID: u32 = 0x75230;
/// Pool id of the fee label (`[0x4a31cc]` = `0x475248`, pushed @ `0x41ad59`).
pub const COMMISSION_FEE_LABEL_ID: u32 = 0x75248;
/// Pool id of the execute label (`[0x4a31d4]` = `0x475250`, pushed @ `0x41aff9`).
pub const COMMISSION_EXECUTE_ID: u32 = 0x75250;
/// Pool id of the fee amount template (`push $0x450880` @ `0x41ad6e`).
pub const COMMISSION_FEE_FORMAT_ID: u32 = 0x50880;

/// Pool ids of the seven commission labels, in commission-id order: the first
/// dword of each 20-byte row of the table at `0x47bcf0`
/// (`pushl 0x47bcf0(,%eax,4)` with `eax = id * 5` @ `0x41aba0`/`0x41ac31`).
/// Each pointer lands on an `.rdata` run the pool exports, so the label is read
/// at runtime and never embedded.
pub const COMMISSION_LABEL_IDS: [u32; 7] = [
    0x4C990, 0x4C9C0, 0x4C9E4, 0x4CA08, 0x4CA30, 0x4CA54, 0x4CA88,
];

/// The amount the fee line prints: the body formats `%d P` with the constant
/// `0xbb8` (`push $0xbb8` @ `0x41ad69`), not with the record's `+8` word.
pub const EXECUTION_FEE: u32 = 0xBB8;

/// Controller destination a commission-1..5 click stores (`movl $3,
/// 0xc4bc2f0` @ `0x41a4b6`).
pub const ASSIGN_DESTINATION: u32 = 3;
/// Screen state a commission-6 click stores (`movl $7, 0xc4bdf5c` @ `0x41a537`).
pub const SKILLS_STATE: u32 = 7;
/// Script page a commission-7 click loads when the item cell array is empty
/// (`push $0x487c80` @ `0x41a593`).
pub const SPECIAL_PAGE: u32 = 0x487C80;
/// Screen state a commission-7 click stores when the array is not empty
/// (`movl $0xa, 0xc4bdf5c` @ `0x41a60d`).
pub const SPECIAL_STATE: u32 = 0xA;

/// Text draw sites of the board body, in native order: the title (`0x41a8c0`),
/// the empty marker (`0x41a91c`), a row label (`0x41ac38`), its DAY line
/// (`0x41acd8`), the fee label (`0x41ad5f`), the formatted fee (`0x41addd`) and
/// the execute label (`0x41afff`). The sites only select the host face; the
/// texts are the pool/`.rdata` runs above.
pub const COMMISSION_TITLE_SITE: u32 = 0x41A8C0;
/// Empty-marker draw site.
pub const COMMISSION_EMPTY_SITE: u32 = 0x41A91C;
/// Row-label draw site.
pub const COMMISSION_LABEL_SITE: u32 = 0x41AC38;
/// DAY-line draw site.
pub const COMMISSION_DAY_SITE: u32 = 0x41ACD8;
/// Fee-label draw site.
pub const COMMISSION_FEE_LABEL_SITE: u32 = 0x41AD5F;
/// Formatted-fee draw site (the shared tail call; the label-only branch reuses
/// the same call).
pub const COMMISSION_FEE_SITE: u32 = 0x41ADDD;
/// Execute-label draw site.
pub const COMMISSION_EXECUTE_SITE: u32 = 0x41AFFF;

/// One commission record: the four native words of a `0xc4bcef0` slot.
///
/// The writer of the array is not located, so the port never invents a record;
/// [`CommissionScreen::insert`] is the write seam for a caller that does have
/// one. `+8` is carried because the writer's contract is unknown: the draw
/// only tests it (`cmpl $0,0x4(%esi)` @ `0x41ace2`) to enable the fee line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommissionRow {
    id: u32,
    deadline: u32,
    fee: u32,
    segment: u32,
}

impl CommissionRow {
    /// One record. The id must be one the click table dispatches (1..=7): the
    /// other words are carried verbatim.
    pub fn new(id: u32, deadline: u32, fee: u32, segment: u32) -> Result<Self> {
        if !(1..=7).contains(&id) {
            bail!(
                "the commission board has no commission {id}: the click table dispatches \
                 ids 1..=5 (`cmpl $4` @ 0x41a416), 6 (`cmp 6` @ 0x41a532) and 7 \
                 (`cmp 7` @ 0x41a55a), and the label table at 0x47bcf0 carries rows 1..=7"
            );
        }
        Ok(Self {
            id,
            deadline,
            fee,
            segment,
        })
    }

    /// Commission id (`+0`).
    pub const fn id(self) -> u32 {
        self.id
    }

    /// Deadline day (`+4`); a record expires once the live day is not before it.
    pub const fn deadline(self) -> u32 {
        self.deadline
    }

    /// The `+8` word, carried; the draw only tests it (nonzero enables the fee
    /// line, `0x41ace2`).
    pub const fn fee(self) -> u32 {
        self.fee
    }

    /// Row art segment (`+0xc`), drawn from `pic\menu\item.tad`.
    pub const fn segment(self) -> u32 {
        self.segment
    }

    /// The click arm's dispatch (`0x41a4ac`–`0x41a658`).
    fn action(self) -> CommissionAction {
        match self.id {
            1..=5 => CommissionAction::Assign {
                destination: ASSIGN_DESTINATION,
                target: self.id + 1,
            },
            6 => CommissionAction::Skills {
                state: SKILLS_STATE,
            },
            _ => CommissionAction::Special {
                page: SPECIAL_PAGE,
                state: SPECIAL_STATE,
            },
        }
    }
}

/// What a commission-row click carries out.
///
/// Every variant is a named boundary, not a wired transition: the destination
/// screens, the skills page and the special page/state are not recovered, so
/// the adapter reports the action instead of switching a state the port does
/// not hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommissionAction {
    /// Commission ids 1..=5 (`0x41a4ac`–`0x41a52d`): the native stores
    /// controller destination 3 (`0xc4bc2f0`) and target `id + 1`
    /// (`0xc4bc2f4`) after a 12-slot free-person scan (`0xc4bce2c` flag 1 and
    /// `0xc4bc60c` record word 0) passes and plays se 1; with no free slot it
    /// plays se 3 and loads the page `0x489990` instead. The port carries the
    /// destination and target; the scan, the se and the page have no model.
    Assign { destination: u32, target: u32 },
    /// Commission 6 (`0x41a537`): store game screen state 7, the skills page.
    Skills { state: u32 },
    /// Commission 7 (`0x41a55a`–`0x41a658`): an empty item cell array
    /// (`0xc4bce64`) loads the page `0x487c80`; otherwise the confirm
    /// `0x407690(1)` leads to screen state `0xa`. Both outcomes are carried
    /// because the cell array belongs to the item box, not to this board.
    Special { page: u32, state: u32 },
}

/// What one board tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommissionUpdate {
    /// A press the board consumed: a row click or a close press.
    pub hit: bool,
    /// The board closes: the close box, a right press anywhere (the native
    /// `0x41a6f5` path), or the port's ESC binding, which feeds the same
    /// right-press byte.
    pub close: bool,
    /// The row click's native action, reported as a named `Open`.
    pub action: Option<CommissionAction>,
}

/// The commission board (`0xc4bdf5c` = 4, update `0x41a370`, draw `0x41a720`).
///
/// The screen owns the four record slots (the native array `0xc4bcef0`), the
/// 1-based row hover (`0xc4bde78`) and the close hover (`0xc4bde80`). The
/// entry arm `0x42a19f` also clears `0xc4bde7c`; no recovered body reads that
/// word, so the port does not carry it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommissionScreen {
    rows: [Option<CommissionRow>; COMMISSION_ROWS],
    hover: u32,
    close_hover: bool,
}

impl Default for CommissionScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl CommissionScreen {
    /// A fresh board. The native writer is not located, so a new screen is
    /// empty instead of inventing commissions; the entry arm only clears the
    /// two hover words.
    pub const fn new() -> Self {
        Self {
            rows: [None; COMMISSION_ROWS],
            hover: 0,
            close_hover: false,
        }
    }

    /// The four record slots, in native order.
    pub const fn rows(&self) -> &[Option<CommissionRow>; COMMISSION_ROWS] {
        &self.rows
    }

    /// The 1-based row hover (`0xc4bde78`), 0 when the pointer is off a row.
    pub const fn hover(&self) -> u32 {
        self.hover
    }

    /// Whether the pointer is inside the close box (`0xc4bde80`).
    pub const fn close_hover(&self) -> bool {
        self.close_hover
    }

    /// Whether the board shows the empty marker (`cmpl $0,0xc4bcef0` @ `0x41a8c5`:
    /// the native tests the first slot only).
    pub fn is_empty(&self) -> bool {
        self.rows[0].is_none()
    }

    /// Place one record in the first empty slot; the writer seam for the
    /// array whose native writer is not located.
    pub fn insert(&mut self, row: CommissionRow) -> Result<usize> {
        let slot = self.rows.iter().position(Option::is_none).ok_or_else(|| {
            anyhow::anyhow!(
                "the commission board holds {COMMISSION_ROWS} records \
                 (0xc4bcef0-0xc4bcf30, `cmpl $0xc4bcf30` @ 0x41a68d); no slot is free"
            )
        })?;
        self.rows[slot] = Some(row);
        Ok(slot)
    }

    /// The per-frame expiry pass (`0x426e19`–`0x426e75`): every live record
    /// whose `+4` deadline is not after `day` (`cmpl 0x4(%edi),%esi; jl keep` @
    /// `0x426e2b`) is removed by shifting the following records up one slot and
    /// zeroing the last (`0x426e35`–`0x426e61`).
    ///
    /// The native loop advances both the slot pointer and the index after a
    /// shift, so the record moved into the vacated slot is not re-tested until
    /// the next tick; the port keeps that order (two consecutive expired
    /// records take two ticks). Returns the number removed.
    pub fn expire(&mut self, day: u32) -> usize {
        let mut removed = 0;
        let mut slot = 0;
        while slot < COMMISSION_ROWS {
            let expired = self.rows[slot].is_some_and(|row| row.id > 0 && day >= row.deadline);
            if !expired {
                slot += 1;
                continue;
            }
            let mut at = slot;
            while at + 1 < COMMISSION_ROWS {
                self.rows[at] = self.rows[at + 1];
                at += 1;
            }
            self.rows[COMMISSION_ROWS - 1] = None;
            removed += 1;
            // The native loop skips the record shifted into this slot.
            slot += 2;
        }
        removed
    }

    /// One update tick in the native order (`0x41a370`): the expiry pass, the
    /// four row arms, then the close box and the two close paths.
    ///
    /// The expiry loop sits outside `0x41a370` (at `0x426e19`) and runs each
    /// frame in the game body; the port runs it at the head of this tick, the
    /// only consumer of the record array.
    pub fn update(&mut self, pointer: &DataPointer, day: u32) -> CommissionUpdate {
        self.expire(day);
        let mut update = CommissionUpdate::default();
        self.hover = 0;
        self.close_hover = false;
        for slot in 0..COMMISSION_ROWS {
            let Some(row) = self.rows[slot] else {
                continue;
            };
            if !commission_row_hit(slot, pointer.x, pointer.y) {
                continue;
            }
            // `0x41a405` stores `i + 1` on the geometry hit, with or without a
            // press; only a left press dispatches (`0x41a40d`).
            self.hover = slot as u32 + 1;
            if !pointer.left_pressed {
                continue;
            }
            update.hit = true;
            update.action = Some(row.action());
        }
        // `0x41a6a1`–`0x41a6f3`: the box sets the close hover, a left press
        // inside leaves; `0x41a6f5`–`0x41a70c`: any right press leaves.
        self.close_hover = in_box(&CLOSE_BOX, pointer.x, pointer.y);
        if (self.close_hover && pointer.left_pressed) || pointer.right_pressed {
            update.hit = true;
            update.close = true;
        }
        update
    }

    /// Queue the board frame (body `0x41a720`): the `item.tad` panel, the
    /// `map.tad` slot-0 emblem, the title, then the empty marker or the rows,
    /// then the close-button art.
    ///
    /// `image` is the executable bytes: the empty marker and the four format
    /// literals are one- or two-unit runs below the pool's admission, so they
    /// are read in place with the native predicate, exactly as the story body
    /// reads its short runs.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        table: &TextTable,
        image: &[u8],
    ) -> Result<()> {
        draw_item_frame(scene, host, PANEL_SEGMENT, PANEL)?;
        draw_segment(scene, host, ICON_SEGMENT, EMBLEM)?;
        let title = commission_text(table, image, COMMISSION_TITLE_ID, "title")?;
        draw_item_text(
            scene,
            host,
            COMMISSION_TITLE_SITE,
            &title,
            TITLE_BOX,
            TITLE_SIZE_PX,
        )?;
        if self.is_empty() {
            let empty = commission_text(table, image, COMMISSION_EMPTY_ID, "empty marker")?;
            draw_item_text(
                scene,
                host,
                COMMISSION_EMPTY_SITE,
                &empty,
                EMPTY_BOX,
                TITLE_SIZE_PX,
            )?;
        } else {
            let day_template = commission_text(table, image, COMMISSION_DAY_ID, "DAY template")?;
            let fee_label =
                commission_text(table, image, COMMISSION_FEE_LABEL_ID, "fee label")?;
            let fee_template =
                commission_text(table, image, COMMISSION_FEE_FORMAT_ID, "fee template")?;
            let execute = commission_text(table, image, COMMISSION_EXECUTE_ID, "execute label")?;
            for slot in 0..COMMISSION_ROWS {
                let Some(row) = self.rows[slot] else {
                    continue;
                };
                draw_item_frame(scene, host, ROW_SEGMENT, commission_row_band(slot))?;
                let label = commission_text(
                    table,
                    image,
                    commission_label_id(row.id)?,
                    "row label",
                )?;
                draw_item_text(
                    scene,
                    host,
                    COMMISSION_LABEL_SITE,
                    &label,
                    commission_label_box(slot, row),
                    RECORD_SIZE_PX,
                )?;
                // A record with neither deadline nor art segment draws its
                // label only (`0x41aba7` jumps past the DAY/fee/execute
                // block).
                if row.deadline != 0 || row.segment != 0 {
                    let day = format_site(
                        &day_template,
                        &[FormatArg::Int(
                            i32::try_from(row.deadline).context("commission deadline")?,
                        )],
                    )?;
                    draw_item_text(
                        scene,
                        host,
                        COMMISSION_DAY_SITE,
                        &day,
                        commission_day_box(slot),
                        RECORD_SIZE_PX,
                    )?;
                    if row.fee > 0 {
                        draw_item_text(
                            scene,
                            host,
                            COMMISSION_FEE_LABEL_SITE,
                            &fee_label,
                            commission_fee_label_box(slot),
                            RECORD_SIZE_PX,
                        )?;
                        let fee = format_site(
                            &fee_template,
                            &[FormatArg::Int(
                                i32::try_from(EXECUTION_FEE).context("execution fee")?,
                            )],
                        )?;
                        draw_item_text(
                            scene,
                            host,
                            COMMISSION_FEE_SITE,
                            &fee,
                            commission_fee_box(slot),
                            RECORD_SIZE_PX,
                        )?;
                    }
                }
                if self.hover == slot as u32 + 1 {
                    draw_item_frame(
                        scene,
                        host,
                        ROW_HOVER_SEGMENT,
                        commission_hover_band(slot, row),
                    )?;
                    draw_item_frame(
                        scene,
                        host,
                        ROW_CHIP_SEGMENT,
                        commission_hover_chip(slot, row),
                    )?;
                }
                if row.deadline != 0 || row.segment != 0 {
                    draw_item_text(
                        scene,
                        host,
                        COMMISSION_EXECUTE_SITE,
                        &execute,
                        commission_execute_box(slot),
                        RECORD_SIZE_PX,
                    )?;
                }
            }
        }
        if self.close_hover {
            draw_item_frame(scene, host, CLOSE_HOVER_SEGMENT, CLOSE_BOX)?;
        }
        draw_item_frame(scene, host, CLOSE_SEGMENT, CLOSE_BOX)?;
        Ok(())
    }
}

/// The row index under a client point (`0x41a392`–`0x41a3f8`), bounds
/// inclusive on `x 962..1052` and `y (193 + 81i) +/- 21`.
pub fn commission_row_hit(slot: usize, x: i32, y: i32) -> bool {
    if slot >= COMMISSION_ROWS {
        return false;
    }
    let centre = ROW_HIT_Y + ROW_STEP * slot as i32;
    x >= ROW_HIT_LEFT
        && x <= ROW_HIT_RIGHT
        && y >= centre - ROW_HALF
        && y <= centre + ROW_HALF
}

/// The pool id of one commission's label; `id` is 1-based like the table at
/// `0x47bcf0`.
pub fn commission_label_id(id: u32) -> Result<u32> {
    match id
        .checked_sub(1)
        .and_then(|at| usize::try_from(at).ok())
        .and_then(|at| COMMISSION_LABEL_IDS.get(at))
    {
        Some(label) => Ok(*label),
        None => bail!(
            "the commission board has no label for commission {id}: the table at 0x47bcf0 \
             carries rows 1..={} (`pushl 0x47bcf0(,%eax,4)` with eax = id * 5 @ 0x41ac31)",
            COMMISSION_LABEL_IDS.len()
        ),
    }
}

/// A row's label box: `(265, y, 800, 40)` (`0x43848000`/`0x44480000`/`0x42200000`
/// @ `0x41ab3f`–`0x41ab53`). `y` is the row centre less 20, and less another
/// 16 when the row also draws its DAY and fee lines (`0x476b20` @ `0x41abeb`).
pub fn commission_label_box(slot: usize, row: CommissionRow) -> Rect {
    Rect {
        x: ROW_TEXT_X,
        y: commission_label_y(slot, row),
        width: 800,
        height: 40,
    }
}

/// A row's DAY box: `(265, centre + 16, 800, 40)` (`0x41ac42`–`0x41ac85`).
pub fn commission_day_box(slot: usize) -> Rect {
    Rect {
        x: ROW_TEXT_X,
        y: ROW_HIT_Y + ROW_STEP * slot as i32 + ROW_DAY_STEP,
        width: 800,
        height: 40,
    }
}

/// A row's fee label box: `(150, centre + 16 - 20, 800, 40)`
/// (`0x43160000`/`0x44480000` @ `0x41ad00`–`0x41ad17`).
pub fn commission_fee_label_box(slot: usize) -> Rect {
    Rect {
        x: FEE_LABEL_X,
        y: ROW_HIT_Y + ROW_STEP * slot as i32 + ROW_DAY_STEP - ROW_BOX_HALF,
        width: 800,
        height: 40,
    }
}

/// A row's fee amount box: `(260, the fee label's y, 400, 40)`
/// (`0x43820000`/`0x43c80000` @ `0x41ad78`–`0x41ad94`).
pub fn commission_fee_box(slot: usize) -> Rect {
    Rect {
        x: FEE_VALUE_X,
        y: ROW_HIT_Y + ROW_STEP * slot as i32 + ROW_DAY_STEP - ROW_BOX_HALF,
        width: 400,
        height: 40,
    }
}

/// A row's execute box: `(907, 192 + 81i - 20, 200, 40)`
/// (`0x4462c000`/`0x43480000`/`0x476cd4`/`0x476b30` @ `0x41afa0`–`0x41afbe`).
pub fn commission_execute_box(slot: usize) -> Rect {
    Rect {
        x: EXECUTE_X,
        y: EXECUTE_Y + ROW_STEP * slot as i32 - ROW_BOX_HALF,
        width: 200,
        height: 40,
    }
}

/// A row's band: x `207..1073`, `y` `234 + 81i +/- 2.5` rounded to the pixel
/// grid (`0x477304`/`0x476954`, `0x476d40`/`0x476ae4`).
pub fn commission_row_band(slot: usize) -> Rect {
    let centre = (ROW_BAND_Y + ROW_STEP * slot as i32) as f32;
    Rect {
        x: ROW_BAND_LEFT,
        y: (centre - ROW_BAND_HALF).round() as i32,
        width: (ROW_BAND_RIGHT - ROW_BAND_LEFT) as u32,
        height: (ROW_BAND_HALF * 2.0).round() as u32,
    }
}

/// The hovered row's band: x `207..1073`, the label box's y `+/- 21`
/// (`0x477304`/`0x476954` and `0x476b34` @ `0x41adec`–`0x41ae14`).
pub fn commission_hover_band(slot: usize, row: CommissionRow) -> Rect {
    commission_hover_rect(ROW_BAND_LEFT, ROW_BAND_RIGHT, slot, row)
}

/// The hovered row's chip: x `962..1052` (the hit strip, `0x476894`/`0x476920`
/// @ `0x41ae2d`/`0x41ae7b`), the same row band height.
pub fn commission_hover_chip(slot: usize, row: CommissionRow) -> Rect {
    commission_hover_rect(ROW_HIT_LEFT, ROW_HIT_RIGHT, slot, row)
}

fn commission_hover_rect(left: i32, right: i32, slot: usize, row: CommissionRow) -> Rect {
    let top = commission_label_y(slot, row) - ROW_HALF;
    Rect {
        x: left,
        y: top,
        width: (right - left) as u32,
        height: (ROW_HALF * 2) as u32,
    }
}

/// A row label's top edge: the row centre less 20, and less another 16 when the
/// row draws its DAY and fee lines (`0x41ab23`–`0x41ab6a` and
/// `0x41abb1`–`0x41abfb`).
fn commission_label_y(slot: usize, row: CommissionRow) -> i32 {
    let centre = ROW_HIT_Y + ROW_STEP * slot as i32;
    if row.deadline == 0 && row.segment == 0 {
        centre - ROW_BOX_HALF
    } else {
        centre - ROW_DAY_STEP - ROW_BOX_HALF
    }
}

/// Read one board text by pool id: the rebuilt pool first, then the executable
/// run in place. The empty marker and the four format literals are one- or
/// two-unit runs that the pool's two-unit admission leaves out, and the native
/// body dereferences the pointer either way.
fn commission_text<'a>(
    table: &'a TextTable,
    image: &[u8],
    id: u32,
    what: &str,
) -> Result<std::borrow::Cow<'a, str>> {
    if let Some(segment) = table.get(id) {
        return Ok(std::borrow::Cow::Borrowed(segment.text()));
    }
    let text = crate::story::read_text_by_id(image, id)
        .with_context(|| format!("Pasture commission {what} run {id:#010x}"))?;
    Ok(std::borrow::Cow::Owned(text))
}
