// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The four secondary screens the interactive arms now open: the person
//! assignment behind a commission row, the commission execution, the network
//! shop and the network live pages.
//!
//! Every screen here is the port's model of a native body the adapter used to
//! report as a named `Open`:
//!
//! * **assignment** — the destination-3 arm of the commission board
//!   (`0x41a41f`–`0x41a52d`): a 12-slot free-person scan over the flags
//!   `0xc4bce2c + 4 i` and the records `0xc4bc60c + 0xa0 i`, then the
//!   controller's destination-3 branch (`0x870f`) opening the random-event
//!   body `0xb9a0` with target `id + 1`; the target-2..6 branch shifts the
//!   executed commission out of `0xc4bcef0` (`0x87ab`–`0x87fc`).
//! * **execution** — screen state `0xa` (`0x9d30`), the timed execution that
//!   plays se 9 (`0x9d87`/`0x9dae`) and leaves the ward state (`0x9f9e`).
//! * **shop** — network sub-page 1 (`0x41b290` update, `0x41baa0` draw): six
//!   rows at `x 211..1063`, `y 215 + 40 i +/- 21`, the four row buttons
//!   (reset `746..778`, buy `781..813`, `+` `867..899`, `-` `902..934`) and
//!   the funds word `0xc4bdef0`; a confirmed buy spends funds
//!   (`0x7b50` type 0) and adds the picked quantities to the item box
//!   (`0xc4bce58 + 12 item`).
//! * **live** — network sub-page 2 (`0x416380` update, `0x416a90` draw): a
//!   grid of live records whose click loads the page its kind names
//!   (`0x4854a8`, `0x487908`, `0x487098`, `0x485b50`, `0x486918`, `0x486090`,
//!   `0x4850e8`, `0x486498`, `0x487488` for kinds 1..9).
//!
//! Port decisions stated where they are used: the live grid keeps 36 cells in
//! a 6 × 6 layout (the native 5 × 11 strips are a scrolling list whose offset
//! the body does not bound), and a room's cancel binding is the delivery
//! frame's right press or ESC, the same byte every other screen's close path
//! reads.

use anyhow::{bail, Result};
use crysirror_core::{
    service::HostServices,
    state::{Color, Rect},
};

use crate::game::{self, commission_label_id, item_name_id};
use crate::render::{NativeDraw, Scene};
use crate::text::TextTable;
use crate::title::DataPointer;

/// Free-person slots the commission scan walks (`0xc4bce2c`–`0xc4bce5c`,
/// `add ecx,0xa0` @ `0x41a443`).
pub const PERSONS: usize = 12;

/// One person slot: the entry flag array word and the four record words the
/// native readiness predicate (`0x7690`) reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PersonSlot {
    /// `0xc4bce2c + 4 i == 1`: the slot is listed.
    pub listed: bool,
    /// Record `+0`: 0 means free (`cmp [ecx],0 @ 0x1a435`).
    pub busy: u32,
    /// Record `+0x34` and `+0x48`: both must be 0 for an execution.
    pub marks: [u32; 2],
    /// Record `+0x50`: must be positive.
    pub duty: i32,
    /// Record `+0x54`: must be positive.
    pub ready: i32,
}

impl PersonSlot {
    /// A listed, free slot with a ready record.
    pub const fn ready(person: u32) -> Self {
        Self {
            listed: true,
            busy: 0,
            marks: [0, 0],
            duty: 1,
            ready: person as i32,
        }
    }

    /// The free-person scan (`0x41a430`–`0x41a438`).
    pub const fn free(&self) -> bool {
        self.listed && self.busy == 0
    }

    /// The readiness predicate (`0x7690`).
    pub const fn executable(&self) -> bool {
        self.marks[0] == 0 && self.marks[1] == 0 && self.duty > 0 && self.ready > 0
    }
}

/// The twelve person slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersonPool {
    slots: [PersonSlot; PERSONS],
}

impl Default for PersonPool {
    fn default() -> Self {
        Self::new()
    }
}

impl PersonPool {
    /// Boot state: the flag array is zeroed `.data`, so no slot is listed
    /// until a save reader seeds one.
    pub const fn new() -> Self {
        Self {
            slots: [PersonSlot {
                listed: false,
                busy: 0,
                marks: [0, 0],
                duty: 0,
                ready: 0,
            }; PERSONS],
        }
    }

    /// Seed one slot; the seam for the save reader.
    pub fn set(&mut self, slot: usize, person: PersonSlot) -> Result<()> {
        let entry = self.slots.get_mut(slot).ok_or_else(|| {
            anyhow::anyhow!(
                "the person pool has {PERSONS} slots (0xc4bce2c-0xc4bce5c, \
                 `cmp eax,0xc4bce5c` @ 0x41a443); slot {slot} is outside"
            )
        })?;
        *entry = person;
        Ok(())
    }

    /// The first slot the free-person scan accepts.
    pub fn free(&self) -> Option<usize> {
        self.slots.iter().position(PersonSlot::free)
    }

    /// One slot's record.
    pub fn slot(&self, slot: usize) -> Option<&PersonSlot> {
        self.slots.get(slot)
    }

    /// Whether one slot's record passes the readiness predicate.
    pub fn executable(&self, slot: usize) -> bool {
        self.slots
            .get(slot)
            .is_some_and(PersonSlot::executable)
    }
}

/// The per-commission person assignment (`0xc4bc48c + 0x30 id`, written by
/// the destination-3 arm and read by the id-7 readiness predicate).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Assignments {
    by_commission: [Option<usize>; 7],
}

impl Assignments {
    pub const fn new() -> Self {
        Self {
            by_commission: [None; 7],
        }
    }

    /// The assigned person slot of commission `id` (1..=7).
    pub fn get(&self, id: u32) -> Option<usize> {
        id.checked_sub(1)
            .and_then(|at| self.by_commission.get(at as usize).copied().flatten())
    }

    /// Store one assignment; an id outside 1..=7 fails by name.
    pub fn set(&mut self, id: u32, slot: usize) -> Result<()> {
        let at = id.checked_sub(1).filter(|at| (*at as usize) < 7).ok_or_else(|| {
            anyhow::anyhow!("the commission board has no commission {id} (ids 1..=7)")
        })?;
        self.by_commission[at as usize] = Some(slot);
        Ok(())
    }

    /// Clear one assignment.
    pub fn clear(&mut self, id: u32) {
        if let Some(at) = id.checked_sub(1).map(|at| at as usize)
            && let Some(entry) = self.by_commission.get_mut(at)
        {
            *entry = None;
        }
    }
}

/// What one room tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomUpdate {
    /// A press the room consumed.
    pub hit: bool,
    /// The cancel binding (close box, right press or ESC): back to the
    /// screen the room was opened from.
    pub close: bool,
    /// The 0-based person slot a confirmed assignment picked.
    pub confirm: Option<usize>,
}

// -- the assignment room (controller destination 3) --------------------------

/// The person picker behind commission ids 1..5.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssignRoom {
    commission: u32,
    free: Vec<usize>,
    hover: u32,
    close_hover: bool,
}

impl AssignRoom {
    /// A room over the free slots the scan found. The caller has already run
    /// the scan: an empty list is the native failure arm, not a room.
    pub fn new(commission: u32, pool: &PersonPool) -> Result<Self> {
        if !(1..=5).contains(&commission) {
            bail!(
                "the assignment arm runs for commission ids 1..=5 (`cmp eax,0x4` @ \
                 0x41a416); commission {commission} has no person picker"
            );
        }
        let free: Vec<usize> = (0..PERSONS).filter(|slot| pool.slot(*slot).is_some_and(PersonSlot::free)).collect();
        if free.is_empty() {
            bail!("the 12-slot free-person scan found no free slot (0x41a41f-0x41a448)");
        }
        Ok(Self {
            commission,
            free,
            hover: 0,
            close_hover: false,
        })
    }

    /// The commission being assigned.
    pub const fn commission(&self) -> u32 {
        self.commission
    }

    /// The free slots the scan accepted.
    pub fn free_slots(&self) -> &[usize] {
        &self.free
    }

    /// The 1-based hover.
    pub const fn hover(&self) -> u32 {
        self.hover
    }

    /// The slot's cell: the item box's cell geometry, three columns.
    pub fn cell_box(&self, index: usize) -> Rect {
        game::cell_frame(index)
    }

    /// One tick: hover over the free-slot cells, confirm on a press, close on
    /// the cancel binding.
    pub fn update(&mut self, pointer: &DataPointer) -> RoomUpdate {
        let mut update = RoomUpdate::default();
        self.hover = 0;
        self.close_hover = game::in_box(&game::CLOSE_BOX, pointer.x, pointer.y);
        for (index, slot) in self.free.iter().enumerate() {
            if !game::in_box(&self.cell_box(index), pointer.x, pointer.y) {
                continue;
            }
            self.hover = index as u32 + 1;
            if pointer.left_pressed {
                update.hit = true;
                update.confirm = Some(*slot);
            }
        }
        if (self.close_hover && pointer.left_pressed) || pointer.right_pressed {
            update.hit = true;
            update.close = true;
        }
        update
    }

    /// Queue the room frame: the shared panel, one cell per free slot with the
    /// commission's label as the title, then the close art.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        table: &TextTable,
        image: &[u8],
    ) -> Result<()> {
        game::draw_item_frame(scene, host, game::PANEL_SEGMENT, game::PANEL)?;
        let label = game::run_text(table, image, commission_label_id(self.commission)?, "commission label")?;
        game::draw_item_text(
            scene,
            host,
            game::COMMISSION_LABEL_SITE,
            &label,
            game::TITLE_BOX,
            game::TITLE_SIZE_PX,
        )?;
        for index in 0..self.free.len() {
            let segment = if self.hover == index as u32 + 1 {
                game::ACTIVE_CELL_SEGMENT
            } else {
                game::CELL_SEGMENT
            };
            game::draw_item_frame(scene, host, segment, self.cell_box(index))?;
        }
        if self.close_hover {
            game::draw_item_frame(scene, host, game::CLOSE_HOVER_SEGMENT, game::CLOSE_BOX)?;
        }
        game::draw_item_frame(scene, host, game::CLOSE_SEGMENT, game::CLOSE_BOX)
    }
}

// -- the execution room (screen state 0xa) ----------------------------------

/// Ticks the native progress needs: `add eax,0x19` per frame to `0xff`
/// (`0x9e02`), then `0x3c` frames of the second phase (`0x9e4d`).
pub const EXECUTION_STEP: u32 = 0x19;
/// The second phase's frame count (`cmp eax,0x3c` @ `0x9e4d`).
pub const EXECUTION_HOLD: u32 = 0x3C;

/// The timed execution behind commission 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionRoom {
    slot: usize,
    progress: u32,
    phase: u32,
    hold: u32,
}

/// What one execution tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutionUpdate {
    /// The screen consumed a press.
    pub hit: bool,
    /// The cancel binding; the native body has no cancel, the port feeds the
    /// delivery frame's ESC/right byte so a stuck execution can be left.
    pub cancel: bool,
    /// The execution ran to its end; `true` when the target was executed.
    pub done: Option<bool>,
}

impl ExecutionRoom {
    /// An execution of person slot `slot` (the assigned record).
    pub fn new(slot: usize) -> Result<Self> {
        if slot >= PERSONS {
            bail!("the execution screen has {PERSONS} person slots; {slot} is outside");
        }
        Ok(Self {
            slot,
            progress: 0,
            phase: 0,
            hold: 0,
        })
    }

    /// The person slot being executed.
    pub const fn slot(&self) -> usize {
        self.slot
    }

    /// The progress word, 0..=0xff.
    pub const fn progress(&self) -> u32 {
        self.progress
    }

    /// The progress bar box: the native quad is the effect object's; the port
    /// draws one bar across the panel.
    pub const fn bar(&self) -> Rect {
        Rect {
            x: game::PANEL.x + 40,
            y: game::PANEL.y + game::PANEL.height as i32 - 70,
            width: game::PANEL.width - 80,
            height: 24,
        }
    }

    /// One tick: a click advances the first phase, then the hold counts down;
    /// the cancel binding leaves.
    pub fn update(&mut self, pointer: &DataPointer) -> ExecutionUpdate {
        let mut update = ExecutionUpdate::default();
        if pointer.right_pressed {
            update.hit = true;
            update.cancel = true;
            return update;
        }
        if pointer.left_pressed {
            update.hit = true;
            if self.phase == 0 {
                self.progress = (self.progress + EXECUTION_STEP).min(0xFF);
                if self.progress >= 0xFF {
                    self.phase = 1;
                    self.hold = 0;
                }
            }
        }
        if self.phase == 1 {
            self.hold += 1;
            if self.hold >= EXECUTION_HOLD {
                self.phase = 2;
                update.done = Some(true);
            }
        }
        update
    }

    /// Queue the execution frame: the panel, a progress bar and the close art.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        _table: &TextTable,
        _image: &[u8],
    ) -> Result<()> {
        game::draw_item_frame(scene, host, game::PANEL_SEGMENT, game::PANEL)?;
        let bar = self.bar();
        let filled = bar.width * self.progress / 0xFF;
        scene.draw(
            host,
            &NativeDraw::Frame {
                site: game::ITEM_SITE,
                segment: game::ACTIVE_CELL_SEGMENT,
                dest: Rect {
                    x: bar.x,
                    y: bar.y,
                    width: filled.max(1),
                    height: bar.height,
                },
                tint: Color([255, 255, 255, 255]),
            },
        )?;
        game::draw_item_frame(scene, host, game::CLOSE_SEGMENT, game::CLOSE_BOX)
    }
}

// -- the network shop (sub-page 1) ------------------------------------------

/// Shop rows (`0xc4bdec0`–`0xc4bded4`, six entries).
pub const SHOP_SLOTS: usize = 6;
/// Row hit band: `x 211..1063` (`0x476d04`, `0x477044`), `y 215 + 40 i +/- 21`
/// (`0x476d10`, `0x476b74`, `0x476b34`).
pub const SHOP_ROW_LEFT: i32 = 211;
pub const SHOP_ROW_RIGHT: i32 = 1063;
pub const SHOP_ROW_Y: i32 = 215;
pub const SHOP_ROW_STEP: i32 = 40;
pub const SHOP_ROW_HALF: i32 = 21;
/// Reset button `x 746..778`, buy `781..813`, `+` `867..899`, `-` `902..934`
/// (`0x476f98`, `0x476fb0`, `0x476fb4`, `0x476fc4`, `0x476fd4`, `0x476fe4`,
/// `0x476fe8`, `0x476ff8`); each is `y` row `+/- 16` (`0x476b20`).
pub const SHOP_RESET: (i32, i32) = (746, 778);
pub const SHOP_BUY: (i32, i32) = (781, 813);
pub const SHOP_INC: (i32, i32) = (867, 899);
pub const SHOP_DEC: (i32, i32) = (902, 934);
pub const SHOP_BUTTON_HALF: i32 = 16;
/// The picked-quantity ceiling (`cmp [..],0x63` @ `0x1b532`).
pub const SHOP_MAX: u32 = 0x63;
/// The bulk step above 0x5a (`0x1b67d`–`0x1b6d3`).
pub const SHOP_BULK: u32 = 0x0A;

/// One shop row: the item record, its unit price, the stock and the picked
/// quantity (`0xc4bdebc`, `0xc4bdec0`, `0xc4bded4`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShopSlot {
    /// Item record (1..=12, `item_name_id`).
    pub item: u32,
    /// Unit price: the first dword of the item's row in `0x47bb54`.
    pub price: u32,
    /// Stock (`0xc4bdec0`); 0 hides the row (`jle 0x1b31b`).
    pub stock: u32,
    /// Picked quantity (`0xc4bded4`).
    pub picked: u32,
}

/// What one shop tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShopUpdate {
    /// A press the room consumed.
    pub hit: bool,
    /// The close box or the cancel binding: back to the hub.
    pub close: bool,
    /// The buy button was pressed; the outcome is [`ShopRoom::purchase`].
    pub buy: bool,
    /// The reset button was pressed.
    pub reset: bool,
}

/// The outcome of a confirmed buy (`0x1b77f`–`0x1b93e`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShopPurchase {
    /// The funds covered the total; the picked quantities were bought.
    Bought {
        /// `(item, quantity)` per picked row.
        items: Vec<(u32, u32)>,
        /// Funds spent.
        total: u32,
    },
    /// The total exceeded the live funds word; se 3 and nothing changed.
    Short { total: u32, funds: u32 },
}

/// The shop sub-page (network sub-page 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShopRoom {
    slots: [ShopSlot; SHOP_SLOTS],
    funds: u32,
    selected: usize,
    hover: u32,
    close_hover: bool,
}

impl Default for ShopRoom {
    fn default() -> Self {
        Self::new()
    }
}

impl ShopRoom {
    /// A fresh shop: the six row arrays are zeroed `.data` in a new session.
    pub const fn new() -> Self {
        Self {
            slots: [ShopSlot {
                item: 0,
                price: 0,
                stock: 0,
                picked: 0,
            }; SHOP_SLOTS],
            funds: 0,
            selected: 0,
            hover: 0,
            close_hover: false,
        }
    }

    /// Seed one row; the seam for the save/network reader.
    pub fn set(&mut self, slot: usize, row: ShopSlot) -> Result<()> {
        let entry = self.slots.get_mut(slot).ok_or_else(|| {
            anyhow::anyhow!("the shop has {SHOP_SLOTS} rows (0xc4bdec0-0xc4bded8); {slot} is outside")
        })?;
        *entry = row;
        Ok(())
    }

    /// Store the live funds word `0xc4bc318`.
    pub fn set_funds(&mut self, funds: u32) {
        self.funds = funds;
    }

    /// The live funds word.
    pub const fn funds(&self) -> u32 {
        self.funds
    }

    /// The selected row (0-based, 0 when none).
    pub const fn selected(&self) -> usize {
        self.selected
    }

    /// One row.
    pub fn slot(&self, index: usize) -> Option<&ShopSlot> {
        self.slots.get(index)
    }

    /// The picked total (`0xc4bdef0`).
    pub fn total(&self) -> u32 {
        self.slots
            .iter()
            .map(|row| row.price.saturating_mul(row.picked))
            .sum()
    }

    fn row_band(index: usize) -> Rect {
        Rect {
            x: SHOP_ROW_LEFT,
            y: SHOP_ROW_Y + SHOP_ROW_STEP * index as i32 - SHOP_ROW_HALF,
            width: (SHOP_ROW_RIGHT - SHOP_ROW_LEFT) as u32,
            height: (SHOP_ROW_HALF * 2) as u32,
        }
    }

    fn button(span: (i32, i32), index: usize) -> Rect {
        let centre = SHOP_ROW_Y + SHOP_ROW_STEP * index as i32;
        Rect {
            x: span.0,
            y: centre - SHOP_BUTTON_HALF,
            width: (span.1 - span.0) as u32,
            height: (SHOP_BUTTON_HALF * 2) as u32,
        }
    }

    /// One tick in the native order (`0x1b2d2`–`0x1ba82`): the six rows, the
    /// selected row's four buttons, the close box and the cancel binding.
    pub fn update(&mut self, pointer: &DataPointer) -> ShopUpdate {
        let mut update = ShopUpdate::default();
        self.hover = 0;
        self.close_hover = false;
        for index in 0..SHOP_SLOTS {
            if self.slots[index].stock == 0 || !game::in_box(&Self::row_band(index), pointer.x, pointer.y) {
                continue;
            }
            self.hover = index as u32 + 1;
            if pointer.left_pressed {
                self.selected = index;
                update.hit = true;
            }
        }
        if self.slots[self.selected].stock != 0 {
            let row = self.selected;
            if game::in_box(&Self::button(SHOP_RESET, row), pointer.x, pointer.y) {
                if pointer.left_pressed {
                    update.hit = true;
                    update.reset = true;
                    self.reset();
                }
            } else if game::in_box(&Self::button(SHOP_BUY, row), pointer.x, pointer.y) {
                if pointer.left_pressed {
                    update.hit = true;
                    update.buy = true;
                }
            } else if game::in_box(&Self::button(SHOP_INC, row), pointer.x, pointer.y) {
                if pointer.left_pressed {
                    update.hit = true;
                    self.increase(row);
                }
            } else if game::in_box(&Self::button(SHOP_DEC, row), pointer.x, pointer.y) {
                if pointer.left_pressed {
                    update.hit = true;
                    self.decrease(row);
                }
            }
        }
        self.close_hover = game::in_box(&game::CLOSE_BOX, pointer.x, pointer.y);
        if (self.close_hover && pointer.left_pressed) || pointer.right_pressed {
            update.hit = true;
            update.close = true;
        }
        update
    }

    /// The `+` button (`0x1b5ca`): one unit, ten above `0x5a`, capped at 0x63.
    pub fn increase(&mut self, row: usize) {
        let Some(slot) = self.slots.get_mut(row) else {
            return;
        };
        if slot.picked >= SHOP_MAX {
            return;
        }
        let step = if slot.picked >= 0x5A { SHOP_BULK } else { 1 };
        slot.picked = (slot.picked + step).min(SHOP_MAX);
    }

    /// The `-` button (`0x1b3e1`): one unit, floored at 0.
    pub fn decrease(&mut self, row: usize) {
        if let Some(slot) = self.slots.get_mut(row) {
            slot.picked = slot.picked.saturating_sub(1);
        }
    }

    /// The reset button (`0x1b99a`): every picked quantity returns to 0.
    pub fn reset(&mut self) {
        for row in &mut self.slots {
            row.picked = 0;
        }
    }

    /// Confirm the buy (`0x1b77f`): a total above the funds fails with se 3;
    /// otherwise the funds are spent and the picked quantities leave the rows.
    pub fn purchase(&mut self) -> ShopPurchase {
        let total = self.total();
        if total > self.funds {
            return ShopPurchase::Short {
                total,
                funds: self.funds,
            };
        }
        self.funds -= total;
        let mut items = Vec::new();
        for row in &mut self.slots {
            if row.picked > 0 {
                items.push((row.item, row.picked));
                row.picked = 0;
            }
        }
        ShopPurchase::Bought { items, total }
    }

    /// Queue the shop frame (`0x41baa0`): the panel, the six row bands, the
    /// selected row's buttons and the close art. The row labels are the item
    /// records' pool names.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        table: &TextTable,
        image: &[u8],
    ) -> Result<()> {
        game::draw_item_frame(scene, host, game::PANEL_SEGMENT, game::PANEL)?;
        for index in 0..SHOP_SLOTS {
            let row = self.slots[index];
            if row.stock == 0 {
                continue;
            }
            let segment = if index == self.selected {
                game::ACTIVE_CELL_SEGMENT
            } else {
                game::CELL_SEGMENT
            };
            game::draw_item_frame(scene, host, segment, Self::row_band(index))?;
            if row.item > 0 {
                let name = game::run_text(table, image, item_name_id(row.item as usize)?, "shop item name")?;
                game::draw_item_text(
                    scene,
                    host,
                    game::NAME_TEXT_SITE,
                    &name,
                    Rect {
                        x: SHOP_ROW_LEFT + 8,
                        y: SHOP_ROW_Y + SHOP_ROW_STEP * index as i32 - SHOP_ROW_HALF + 2,
                        width: (SHOP_ROW_RIGHT - SHOP_ROW_LEFT) as u32 - 16,
                        height: (SHOP_ROW_HALF * 2) as u32 - 4,
                    },
                    game::RECORD_SIZE_PX,
                )?;
                let count = format!("x{}", row.picked);
                game::draw_item_text(
                    scene,
                    host,
                    game::COUNT_TEXT_SITE,
                    &count,
                    Rect {
                        x: SHOP_INC.1 + 8,
                        y: SHOP_ROW_Y + SHOP_ROW_STEP * index as i32 - SHOP_ROW_HALF + 2,
                        width: 120,
                        height: (SHOP_ROW_HALF * 2) as u32 - 4,
                    },
                    game::COUNT_SIZE_PX,
                )?;
            }
        }
        if self.close_hover {
            game::draw_item_frame(scene, host, game::CLOSE_HOVER_SEGMENT, game::CLOSE_BOX)?;
        }
        game::draw_item_frame(scene, host, game::CLOSE_SEGMENT, game::CLOSE_BOX)
    }
}

// -- the network live page (sub-page 2) -------------------------------------

/// Live records (`0xc4bc414`-region, 0xc-byte entries, 36 drawn).
pub const LIVE_CELLS: usize = 36;
/// The live grid the port lays out: six columns by six rows inside the panel.
pub const LIVE_COLUMNS: usize = 6;
pub const LIVE_ROWS: usize = 6;
pub const LIVE_LEFT: i32 = 250;
pub const LIVE_TOP: i32 = 170;
pub const LIVE_STEP_X: i32 = 160;
pub const LIVE_STEP_Y: i32 = 70;
pub const LIVE_HALF_X: i32 = 70;
pub const LIVE_HALF_Y: i32 = 30;

/// The page each live kind loads (`0x164ae`–`0x167c2`).
pub const LIVE_PAGES: [(u32, u32); 9] = [
    (1, 0x4854A8),
    (2, 0x487908),
    (3, 0x487098),
    (4, 0x485B50),
    (5, 0x486918),
    (6, 0x486090),
    (7, 0x4850E8),
    (8, 0x486498),
    (9, 0x487488),
];

/// The page a live record's kind loads, or `None` for an empty/unknown row.
pub fn live_page(kind: u32) -> Option<u32> {
    LIVE_PAGES
        .iter()
        .find(|(known, _)| *known == kind)
        .map(|(_, page)| *page)
}

/// One live record (`+0` kind/page key, `+4` word, `+8` watched flag).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveCell {
    /// The record's kind word (`+0`), 1..=9 to load a page.
    pub kind: u32,
    /// Duration/timer word (`+4`).
    pub duration: u32,
    /// The watched flag (`+8`).
    pub watched: bool,
}

/// What one live tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveUpdate {
    /// A press the room consumed.
    pub hit: bool,
    /// The close box or the cancel binding: back to the hub.
    pub close: bool,
    /// The page a clicked cell loads.
    pub page: Option<u32>,
}

/// The live sub-page (network sub-page 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveRoom {
    cells: [LiveCell; LIVE_CELLS],
    hover: u32,
    close_hover: bool,
}

impl Default for LiveRoom {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveRoom {
    /// A fresh page: the record array is zeroed `.data` in a new session.
    pub const fn new() -> Self {
        Self {
            cells: [LiveCell {
                kind: 0,
                duration: 0,
                watched: false,
            }; LIVE_CELLS],
            hover: 0,
            close_hover: false,
        }
    }

    /// Seed one record; the seam for the save reader.
    pub fn set(&mut self, index: usize, cell: LiveCell) -> Result<()> {
        let entry = self.cells.get_mut(index).ok_or_else(|| {
            anyhow::anyhow!("the live page holds {LIVE_CELLS} records (0xc4bc414-0xc4bc4c4); {index} is outside")
        })?;
        *entry = cell;
        Ok(())
    }

    /// One record.
    pub fn cell(&self, index: usize) -> Option<&LiveCell> {
        self.cells.get(index)
    }

    /// Seed the nine recovered kind rows, so a fresh session shows the page
    /// catalogue the click table names. This is the port's catalogue seam; the
    /// native array itself is save data.
    pub fn with_catalog() -> Self {
        let mut room = Self::new();
        for (index, (kind, _)) in LIVE_PAGES.iter().enumerate() {
            room.cells[index] = LiveCell {
                kind: *kind,
                duration: 0,
                watched: false,
            };
        }
        room
    }

    /// The cell's box: six columns by six rows (port layout, see the module
    /// note).
    pub const fn cell_box(index: usize) -> Rect {
        let column = (index % LIVE_COLUMNS) as i32;
        let row = (index / LIVE_COLUMNS) as i32;
        Rect {
            x: LIVE_LEFT + LIVE_STEP_X * column - LIVE_HALF_X,
            y: LIVE_TOP + LIVE_STEP_Y * row - LIVE_HALF_Y,
            width: (LIVE_HALF_X * 2) as u32,
            height: (LIVE_HALF_Y * 2) as u32,
        }
    }

    /// One tick (`0x16380`): the grid, then the close box and cancel binding.
    pub fn update(&mut self, pointer: &DataPointer) -> LiveUpdate {
        let mut update = LiveUpdate::default();
        self.hover = 0;
        self.close_hover = false;
        for index in 0..LIVE_CELLS {
            let cell = self.cells[index];
            if cell.kind == 0 || !game::in_box(&Self::cell_box(index), pointer.x, pointer.y) {
                continue;
            }
            self.hover = index as u32 + 1;
            if pointer.left_pressed {
                update.hit = true;
                update.page = live_page(cell.kind);
                self.cells[index].watched = true;
            }
        }
        self.close_hover = game::in_box(&game::CLOSE_BOX, pointer.x, pointer.y);
        if (self.close_hover && pointer.left_pressed) || pointer.right_pressed {
            update.hit = true;
            update.close = true;
        }
        update
    }

    /// Queue the live frame (`0x416a90`): the panel, one band per record, the
    /// hovered band and the close art.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        _table: &TextTable,
        _image: &[u8],
    ) -> Result<()> {
        game::draw_item_frame(scene, host, game::PANEL_SEGMENT, game::PANEL)?;
        for index in 0..LIVE_CELLS {
            if self.cells[index].kind == 0 {
                continue;
            }
            let segment = if self.hover == index as u32 + 1 {
                game::ACTIVE_CELL_SEGMENT
            } else {
                game::CELL_SEGMENT
            };
            game::draw_item_frame(scene, host, segment, Self::cell_box(index))?;
        }
        if self.close_hover {
            game::draw_item_frame(scene, host, game::CLOSE_HOVER_SEGMENT, game::CLOSE_BOX)?;
        }
        game::draw_item_frame(scene, host, game::CLOSE_SEGMENT, game::CLOSE_BOX)
    }
}
