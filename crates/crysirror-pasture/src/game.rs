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
//!   screen state 4, slot 1 state 5, slot 2 state 6, slot 3 state 7, slot 4
//!   **state `0x14`** (the DATA save/load screen, store @ `0x42a2b8`) with the
//!   DATA object reset to save direction 0 (`0x42a2c2`–`0x42a324`). The sixth
//!   slot's arm sits after the six-slot loop (`cmp [esi+0x30], 6` @ `0x42a340`):
//!   a left press with hover word 6 stores **state `0x15`** (the settings
//!   screen) at `0x42a3aa` and clears the settings object's 0x4c-byte blocks
//!   (`0x42a38d`–`0x42a3d0`; design 08.19).
//! * No quick save/load exists: the window procedure polls only the three
//!   modifiers (`0x444a1a`–`0x444b9d`) and the three mouse buttons
//!   (`0x425bc1`/`0x425bf9`/`0x425c2a`); the image imports no other key-state
//!   source, so the port binds no F5/F9 key (README delivery bridge).

use anyhow::{Result, bail};
use crysirror_core::{service::HostServices, state::{Color, Rect}};

use crate::render::{NativeDraw, Scene};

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
            GameScreen::Data => 0x14,
            GameScreen::Settings => 0x15,
        }
    }

    /// The state's name, for diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            GameScreen::Map => "map",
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
    /// Slots 0–3 store states 4–7 whose screens (`0x42a0d0`'s item branches)
    /// are unrecovered; slot 4 stores screen state `0x14` (the DATA save/load
    /// screen) and resets the DATA object to the save direction; slot 5 stores
    /// screen state `0x15` (the settings screen, design 08.19).
    pub fn dispatch(self) -> Result<Option<CommandDispatch>> {
        match self.0 {
            4 => Ok(Some(CommandDispatch::Data)),
            5 => Ok(Some(CommandDispatch::Settings)),
            0..=3 => bail!(
                "Open: the screen behind command-bar item {} is not recovered \
                 (update 0x42a0d0 stores game screen state {} @ 0x42a18c..0x42a281; \
                 the object initialisation of item records stays open)",
                self.0,
                self.0 + 4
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
