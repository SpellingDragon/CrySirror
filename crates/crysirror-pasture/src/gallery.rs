// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The title gallery behind title item 2 (controller destination 1, target 2:
//! `0x44078` stores `0xc4bc2e4 = 2`, `0xc4bc2f0 = 1`, `0xc4bc2f4 = 2`; the
//! controller's target-2 branch `0x82d6` initialises the object at
//! `0xc4ceec8` and sets the title sub-state `0xc4cf5a4 = 3`; the title update
//! dispatches that sub-state to `0x1af0`, and the title draw `0x44290`
//! dispatches it to the gallery draw `0x3ca0`).
//!
//! The screen is the CG gallery: a category strip, nine portrait tabs per
//! category, a 9 × 3 thumbnail grid of case ids, two page arrows, and the
//! viewer that opens one case (state `[0xc4ceec8] = 1`, case word
//! `[0xc4ceef4]`).
//!
//! Evidence, all from the object's own words:
//!
//! * category strip: x `438..1198`, y `185..199`, 95 px cells (`0x476e50`,
//!   `0x477094`, `0x476cc8`, `0x476ce8`, `0x476c1c` @ `0x1b35`–`0x1bba`);
//!   the clicked cell stores `category = hover + page` (`0x1f08`).
//! * portrait tabs: nine boxes centred at `466 + 88 i` (`0x476e64`,
//!   `0x476c0c`), y `47..167` (`0x476b90`, `0x476ca8`), half 60
//!   (`0x476bb8`) @ `0x1e63`–`0x1f36`; a click stores the tab and resets the
//!   portrait index.
//! * grid: 27 cells at `468 + 100 col`, `257 + 100 row`, half 41 (`0x476e68`,
//!   `0x476d78`, `0x476c30`, `0x476b78`) @ `0x1f40`–`0x2031`; the cell word is
//!   a case id, `0` means absent and the unlocked array at `0xc4ceab4` gates
//!   the thumbnail.
//! * arrows: two boxes centred `413` and `1223`, y `176..208`, half 16
//!   (`0x476e38`, `0x476fbc`, `0x476cb8`, `0x476cfc`, `0x476b20` @ `0x1c8f`).
//! * tables: the eight 0x9c-byte category rows at `0x47a038` carry the
//!   portrait count (`+0`), the portrait ids (`+4..`), the 27 grid case ids
//!   (`+0x14..`) and the category number/count (`+0x94`, `+0x98`). Row `0` is
//!   the empty default (`category` starts at 1, `0x82d6`).
//! * the two containers: `pic\menu\gal.tad` (literal RVA `0x52224`, 18
//!   segments) and `pic\icon\gal.tad` (literal RVA `0x52d8`, 233 segments).
//!   The per-case thumbnails are the icon atlas' segments, indexed by the case
//!   id (the largest table id is 155 < 233).
//!
//! Port decisions, recorded here because the bytes do not fix them:
//!
//! * the native viewer's per-case quad table `0x47c27c` (four 9-float rows per
//!   case) is recorded but its float semantics are not established (the rows
//!   also carry per-voice subtitle positions). The port centres the selected
//!   case's icon-atlas thumbnail in the panel instead of guessing the quad.
//! * the native strip click composes `tab + page`; this build's table has
//!   seven categories, so the port clamps the strip to 1..=7 and the arrows
//!   move the category by one with wrap.

use anyhow::Result;
use crysirror_core::{service::HostServices, state::Rect};

use crate::game::{self, CLOSE_BOX, PANEL, TITLE_SIZE_PX, TITLE_BOX};
use crate::render::{NativeDraw, Scene, TextStyle};
use crate::text::TextTable;
use crate::title::DataPointer;

/// The menu/thumbnail container literal (`pic\menu\gal.tad`, 18 segments).
pub const MENU_SITE: u32 = 0x76504;
/// The per-case icon container literal (`pic\icon\gal.tad`, 233 segments).
pub const ICON_SITE: u32 = 0x766C0;

/// Strips the menu shows (`0x1b98`–`0x1bc1`: indices clamp to 0..7).
pub const STRIP_CELLS: usize = 8;
pub const STRIP_LEFT: i32 = 438;
pub const STRIP_RIGHT: i32 = 1198;
pub const STRIP_TOP: i32 = 185;
pub const STRIP_BOTTOM: i32 = 199;
pub const STRIP_STEP: i32 = 95;

/// Portrait tabs (`0x1e80`–`0x1f3a`).
pub const TABS: usize = 9;
pub const TAB_CENTRE_X: i32 = 466;
pub const TAB_CENTRE_Y: i32 = 107;
pub const TAB_STEP_X: i32 = 88;
pub const TAB_HALF: i32 = 60;

/// Grid cells (`0x1f40`–`0x2031`).
pub const GRID_COLUMNS: usize = 9;
pub const GRID_ROWS: usize = 3;
pub const GRID_CELLS: usize = GRID_COLUMNS * GRID_ROWS;
pub const GRID_LEFT: i32 = 468;
pub const GRID_TOP: i32 = 257;
pub const GRID_STEP: i32 = 100;
pub const GRID_HALF: i32 = 41;

/// Page arrows (`0x1cb0`–`0x1d84`).
pub const ARROW_CENTRE_X: [i32; 2] = [413, 1223];
pub const ARROW_CENTRE_Y: i32 = 192;
pub const ARROW_HALF: i32 = 16;

/// The viewer's thumbnail box: the panel's inner area, centred, 16:9
/// (port decision; see the module note).
pub const VIEW_BOX: Rect = Rect {
    x: 400,
    y: 140,
    width: 480,
    height: 320,
};

/// The close-button art the shared item container draws (`push 0xe`/`push 0xf`).
pub const CLOSE_SEGMENT: usize = game::CLOSE_SEGMENT;
pub const CLOSE_HOVER_SEGMENT: usize = game::CLOSE_HOVER_SEGMENT;

/// One category row of the table at `0x47a038`.
#[derive(Clone, Copy, Debug)]
pub struct Category {
    /// Portrait ids (`+4`, `+8`, …; the `+0` word is the count).
    pub portraits: &'static [u32],
    /// The 27 grid case ids (`+0x14..`); `0` is an absent cell.
    pub cells: &'static [u32; GRID_CELLS],
}

/// The eight rows of `0x47a038`; row 0 is the empty default the object clears
/// to (`0x82d6`) and the menu starts at category 1 (`0xc4ceedc = 1`).
pub static CATEGORIES: [Category; 8] = [
    Category {
        portraits: &[],
        cells: &[0; GRID_CELLS],
    },
    Category {
        portraits: &[1, 11, 14],
        cells: &[
            21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 35, 36, 37, 38, 39, 40, 0, 0, 0,
            0, 0, 0, 0, 0,
        ],
    },
    Category {
        portraits: &[1, 2],
        cells: &[
            41, 42, 43, 44, 45, 46, 47, 50, 54, 55, 56, 57, 58, 59, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0,
        ],
    },
    Category {
        portraits: &[2, 3, 15],
        cells: &[
            61, 62, 63, 64, 65, 66, 67, 68, 70, 76, 77, 78, 79, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0,
        ],
    },
    Category {
        portraits: &[2, 4, 19],
        cells: &[
            81, 82, 83, 85, 86, 87, 88, 90, 96, 97, 98, 99, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0,
        ],
    },
    Category {
        portraits: &[2, 5, 30],
        cells: &[
            101, 102, 103, 104, 105, 106, 107, 109, 110, 111, 112, 114, 115, 116, 117, 118, 119,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
    },
    Category {
        portraits: &[3, 6, 18, 20],
        cells: &[
            122, 124, 125, 126, 127, 130, 136, 137, 138, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0,
        ],
    },
    Category {
        portraits: &[2, 7, 8],
        cells: &[
            141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 155, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0,
        ],
    },
];

/// The case ids the unlocked array gates (`0xc4ceab4 + 4 * case`); the port
/// starts with every case locked, the same zeroed `.data` state as a fresh
/// session, and [`GalleryScreen::unlock`] is the seam the save reader uses.
pub const CASES: usize = 256;

/// One gallery tick's result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GalleryUpdate {
    /// A press the screen consumed.
    pub hit: bool,
    /// The close box, a right press or the ESC binding: back to the title menu
    /// from the menu, or back to the menu from the viewer.
    pub close: bool,
    /// The se the screen played.
    pub se_site: Option<u32>,
    /// The viewer the screen opened: the case id.
    pub open_case: Option<u32>,
}

/// Se sites the gallery body uses (`push 1` before `call 0x6e60`).
pub const STRIP_SE_SITE: u32 = 0x001D2A;
/// The portrait-tab click se (`0x1e23`).
pub const TAB_SE_SITE: u32 = 0x001E23;
/// The grid click se (`0x202a`).
pub const CELL_SE_SITE: u32 = 0x00202A;
/// The viewer's click se (`0x2b9c`).
pub const VIEWER_SE_SITE: u32 = 0x002B9C;
/// The viewer's per-case se roll (`rand() % 5 + 0x14`, `0x1731`).
pub const VIEWER_ROLL_SITE: u32 = 0x001731;
/// The viewer's voice bank (`0x1ac1`).
pub const VIEWER_VOICE_SITE: u32 = 0x001AC1;

/// Which half of the screen owns the frame (`0xc4ceec8`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GalleryMode {
    /// `0`: the category/portrait/grid menu.
    #[default]
    Menu,
    /// `1`: one case in the viewer.
    Viewer,
}

/// The gallery object (`0xc4ceec8`), in the port's field names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryScreen {
    mode: GalleryMode,
    category: usize,
    page: usize,
    portrait: usize,
    tab_hover: u32,
    strip_hover: bool,
    arrow_hover: u32,
    cell_hover: u32,
    close_hover: bool,
    case: u32,
    variants: u32,
    variant: u32,
    voice: u32,
    unlocked: [bool; CASES],
}

impl Default for GalleryScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl GalleryScreen {
    /// A fresh gallery: state 0, category 1, page 0 (the `0x82d6` init).
    pub const fn new() -> Self {
        Self {
            mode: GalleryMode::Menu,
            category: 1,
            page: 0,
            portrait: 0,
            tab_hover: 0,
            strip_hover: false,
            arrow_hover: 0,
            cell_hover: 0,
            close_hover: false,
            case: 0,
            variants: 0,
            variant: 0,
            voice: 0,
            unlocked: [false; CASES],
        }
    }

    /// The current half.
    pub const fn mode(&self) -> GalleryMode {
        self.mode
    }

    /// The selected category, 1..=7.
    pub const fn category(&self) -> usize {
        self.category
    }

    /// The strip page (`0xc4ceecc`); this build's table fits on page 0.
    pub const fn page(&self) -> usize {
        self.page
    }

    /// The portrait index inside the category (`0xc4ceef0`).
    pub const fn portrait(&self) -> usize {
        self.portrait
    }

    /// The 1-based tab hover (`0xc4ceed8`).
    pub const fn tab_hover(&self) -> u32 {
        self.tab_hover
    }

    /// The strip hover flag (`0xc4ceed4`).
    pub const fn strip_hover(&self) -> bool {
        self.strip_hover
    }

    /// The 1-based arrow hover (`0xc4ceed0`).
    pub const fn arrow_hover(&self) -> u32 {
        self.arrow_hover
    }

    /// The 1-based grid hover (`0xc4ceee0`).
    pub const fn cell_hover(&self) -> u32 {
        self.cell_hover
    }

    /// The viewer's case id (`0xc4ceef4`), 0 in the menu.
    pub const fn case(&self) -> u32 {
        self.case
    }

    /// The viewer's variant index (`0xc4cef00`).
    pub const fn variant(&self) -> u32 {
        self.variant
    }

    /// The viewer's voice index (`0xc4cef30`).
    pub const fn voice(&self) -> u32 {
        self.voice
    }

    /// Whether one case id is unlocked (`0xc4ceab4 + 4 * case`); an id outside
    /// the array reads as locked.
    pub fn unlocked(&self, case: u32) -> bool {
        self.unlocked
            .get(usize::try_from(case).unwrap_or(usize::MAX))
            .copied()
            .unwrap_or(false)
    }

    /// Unlock one case, the seam for the save reader.
    pub fn unlock(&mut self, case: u32) -> Result<()> {
        let slot = usize::try_from(case)
            .ok()
            .filter(|slot| *slot < CASES)
            .ok_or_else(|| anyhow::anyhow!("gallery case {case} outside the {CASES}-entry array"))?;
        self.unlocked[slot] = true;
        Ok(())
    }

    /// The open category's row.
    pub fn active(&self) -> &'static Category {
        &CATEGORIES[self.category.min(CATEGORIES.len() - 1)]
    }

    /// The selected portrait id, when the category carries one.
    pub fn portrait_id(&self) -> u32 {
        self.active()
            .portraits
            .get(self.portrait)
            .copied()
            .unwrap_or(0)
    }

    /// One grid cell's case id (0 = absent).
    pub fn cell(&self, index: usize) -> u32 {
        self.active().cells.get(index).copied().unwrap_or(0)
    }

    /// Open one case in the viewer (`0xc4ceec8 = 1`, `0xc4ceef4 = case`).
    ///
    /// The native init also clears the variant/voice words (`0x203e`–`0x20ff`).
    pub fn open_case(&mut self, case: u32) -> Result<()> {
        if !self.unlocked(case) {
            anyhow::bail!(
                "gallery case {case} is locked: the unlocked array at 0xc4ceab4 gates the \
                 thumbnail (`cmp [eax*4+0xc4ceab4],1` @ 0x1f86)"
            );
        }
        self.mode = GalleryMode::Viewer;
        self.case = case;
        self.variant = 0;
        self.voice = 0;
        self.variants = 3;
        Ok(())
    }

    /// Leave the viewer for the menu (`0xc4ceec8 = 0`).
    pub fn close_case(&mut self) {
        self.mode = GalleryMode::Menu;
        self.case = 0;
        self.variant = 0;
        self.voice = 0;
        self.variants = 0;
    }

    /// One update tick in the native order (`0x1af0`): the strip, the tabs,
    /// the grid, the arrows and the close box; in the viewer the variant and
    /// voice cycles (`0x25ca`).
    pub fn update(&mut self, pointer: &DataPointer) -> GalleryUpdate {
        let mut update = GalleryUpdate::default();
        if self.mode == GalleryMode::Viewer {
            return self.update_viewer(pointer, update);
        }
        self.arrow_hover = 0;
        self.strip_hover = false;
        self.tab_hover = 0;
        self.cell_hover = 0;
        self.close_hover = false;
        // `0x1b35`–`0x1c14`: the strip stores the clicked cell as the selection
        // (`page + hover` in the native composition; this build has seven
        // categories, so the port clamps to 1..=7).
        if pointer.x >= STRIP_LEFT
            && pointer.x <= STRIP_RIGHT
            && pointer.y >= STRIP_TOP
            && pointer.y <= STRIP_BOTTOM
        {
            let index = ((pointer.x - STRIP_LEFT) / STRIP_STEP).clamp(0, STRIP_CELLS as i32 - 1);
            self.strip_hover = true;
            if pointer.left_pressed {
                self.category = (index as usize + 1).min(CATEGORIES.len() - 1);
                self.portrait = 0;
                self.page = 0;
                update.hit = true;
                update.se_site = Some(STRIP_SE_SITE);
            }
        }
        // `0x1cb0`–`0x1d84`: the two arrows move the category with wrap.
        for (index, centre) in ARROW_CENTRE_X.into_iter().enumerate() {
            if !game::in_box(
                &Rect {
                    x: centre - ARROW_HALF,
                    y: ARROW_CENTRE_Y - ARROW_HALF,
                    width: (ARROW_HALF * 2) as u32,
                    height: (ARROW_HALF * 2) as u32,
                },
                pointer.x,
                pointer.y,
            ) {
                continue;
            }
            self.arrow_hover = index as u32 + 1;
            if pointer.left_pressed {
                let last = CATEGORIES.len() - 1;
                self.category = if index == 0 {
                    if self.category <= 1 { last } else { self.category - 1 }
                } else if self.category >= last {
                    1
                } else {
                    self.category + 1
                };
                self.portrait = 0;
                update.hit = true;
                update.se_site = Some(STRIP_SE_SITE);
            }
        }
        // `0x1e63`–`0x1f36`: the nine portrait tabs.
        for index in 0..TABS {
            let centre = TAB_CENTRE_X + TAB_STEP_X * index as i32;
            if !game::in_box(
                &Rect {
                    x: centre - TAB_HALF,
                    y: TAB_CENTRE_Y - TAB_HALF,
                    width: (TAB_HALF * 2) as u32,
                    height: (TAB_HALF * 2) as u32,
                },
                pointer.x,
                pointer.y,
            ) {
                continue;
            }
            self.tab_hover = index as u32 + 1;
            if pointer.left_pressed && (index as usize) < self.active().portraits.len() {
                self.portrait = index;
                update.hit = true;
                update.se_site = Some(TAB_SE_SITE);
            }
        }
        // `0x1f40`–`0x2031`: the 27 grid cells.
        for row in 0..GRID_ROWS {
            for column in 0..GRID_COLUMNS {
                let index = row * GRID_COLUMNS + column;
                let case = self.cell(index);
                if case == 0 || !self.unlocked(case) {
                    continue;
                }
                let centre_x = GRID_LEFT + GRID_STEP * column as i32;
                let centre_y = GRID_TOP + GRID_STEP * row as i32;
                if !game::in_box(
                    &Rect {
                        x: centre_x - GRID_HALF,
                        y: centre_y - GRID_HALF,
                        width: (GRID_HALF * 2) as u32,
                        height: (GRID_HALF * 2) as u32,
                    },
                    pointer.x,
                    pointer.y,
                ) {
                    continue;
                }
                self.cell_hover = index as u32 + 1;
                if pointer.left_pressed {
                    update.hit = true;
                    update.se_site = Some(CELL_SE_SITE);
                    update.open_case = Some(case);
                }
            }
        }
        // `0x203e`–`0x20a0`: the viewer init when a cell was clicked.
        if let Some(case) = update.open_case {
            self.mode = GalleryMode::Viewer;
            self.case = case;
            self.variant = 0;
            self.voice = 0;
            self.variants = 3;
        }
        // The close box and the two close paths.
        const OUTFIT_BOX: Rect = Rect {
            x: 20,
            y: 642,
            width: 60,
            height: 60,
        };
        const NATIVE_CLOSE_BOX: Rect = Rect {
            x: 1045,
            y: 636,
            width: 116,
            height: 52,
        };
        if pointer.left_pressed
            && self.active().portraits.len() > 1
            && game::in_box(&OUTFIT_BOX, pointer.x, pointer.y)
        {
            self.portrait = (self.portrait + 1) % self.active().portraits.len();
            update.hit = true;
            update.se_site = Some(TAB_SE_SITE);
        }
        self.close_hover = game::in_box(&CLOSE_BOX, pointer.x, pointer.y)
            || game::in_box(&NATIVE_CLOSE_BOX, pointer.x, pointer.y);
        if (self.close_hover && pointer.left_pressed) || pointer.right_pressed {
            update.hit = true;
            update.close = true;
        }
        update
    }

    /// The viewer's tick (`0x25ca`): the variant cycle (`0xc4cef00`), the
    /// voice cycle (`0xc4cef30`) and the back path.
    fn update_viewer(&mut self, pointer: &DataPointer, mut update: GalleryUpdate) -> GalleryUpdate {
        let close = game::in_box(&CLOSE_BOX, pointer.x, pointer.y);
        self.close_hover = close;
        if (close && pointer.left_pressed) || pointer.right_pressed {
            self.close_case();
            update.hit = true;
            update.close = true;
            return update;
        }
        // `0x27fa`–`0x2848`: the wheel moves the variant inside 0..variants.
        if pointer.wheel_down {
            self.variant = self.variant.saturating_sub(1);
        }
        if pointer.wheel_up && self.variant + 1 < self.variants {
            self.variant += 1;
        }
        // `0x2756`–`0x27de`: a click advances the voice index 0..=3 and resets
        // the two flags.
        if pointer.left_pressed {
            self.voice = (self.voice + 1) % 4;
            update.hit = true;
            update.se_site = Some(VIEWER_SE_SITE);
        }
        update
    }

    /// Queue the menu or viewer frame (`0x3ca0`, state 0 body; the viewer is
    /// the state-1 branch `0x4f3d`).
    ///
    /// The shell is the shared item panel and close art; the per-case pictures
    /// are the icon atlas' segments, indexed by the case id. `text` and `image`
    /// are unused by this body (the gallery draws no pool text), kept because
    /// every screen draw takes the same arguments.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        _table: &TextTable,
        image: &[u8],
    ) -> Result<()> {
        if scene.has_site(MENU_SITE) {
            return self.draw_native(scene, host, image);
        }
        game::draw_item_frame(scene, host, game::PANEL_SEGMENT, PANEL)?;
        match self.mode {
            GalleryMode::Viewer => {
                self.draw_case(scene, host, self.case, VIEW_BOX)?;
            }
            GalleryMode::Menu => {
                for index in 0..STRIP_CELLS {
                    let left = STRIP_LEFT + STRIP_STEP * index as i32;
                    let band = Rect {
                        x: left,
                        y: STRIP_TOP,
                        width: (STRIP_RIGHT - STRIP_LEFT) as u32 / STRIP_CELLS as u32,
                        height: (STRIP_BOTTOM - STRIP_TOP) as u32,
                    };
                    let segment = if self.category == index + 1 {
                        game::ROW_HOVER_SEGMENT
                    } else {
                        game::ROW_SEGMENT
                    };
                    game::draw_item_frame(scene, host, segment, band)?;
                }
                for index in 0..self.active().portraits.len().min(TABS) {
                    let centre = TAB_CENTRE_X + TAB_STEP_X * index as i32;
                    let frame = Rect {
                        x: centre - TAB_HALF,
                        y: TAB_CENTRE_Y - TAB_HALF,
                        width: (TAB_HALF * 2) as u32,
                        height: (TAB_HALF * 2) as u32,
                    };
                    let segment = if self.portrait == index {
                        game::ROW_HOVER_SEGMENT
                    } else if self.tab_hover == index as u32 + 1 {
                        game::ROW_CHIP_SEGMENT
                    } else {
                        game::ROW_SEGMENT
                    };
                    game::draw_item_frame(scene, host, segment, frame)?;
                    self.draw_case(scene, host, self.active().portraits[index], frame)?;
                }
                for row in 0..GRID_ROWS {
                    for column in 0..GRID_COLUMNS {
                        let index = row * GRID_COLUMNS + column;
                        let case = self.cell(index);
                        if case == 0 || !self.unlocked(case) {
                            continue;
                        }
                        let centre_x = GRID_LEFT + GRID_STEP * column as i32;
                        let centre_y = GRID_TOP + GRID_STEP * row as i32;
                        let frame = Rect {
                            x: centre_x - GRID_HALF,
                            y: centre_y - GRID_HALF,
                            width: (GRID_HALF * 2) as u32,
                            height: (GRID_HALF * 2) as u32,
                        };
                        let segment = if self.cell_hover == index as u32 + 1 {
                            game::ROW_HOVER_SEGMENT
                        } else {
                            game::ROW_SEGMENT
                        };
                        game::draw_item_frame(scene, host, segment, frame)?;
                        self.draw_case(scene, host, case, frame)?;
                    }
                }
            }
        }
        if self.close_hover {
            game::draw_item_frame(scene, host, CLOSE_HOVER_SEGMENT, CLOSE_BOX)?;
        }
        game::draw_item_frame(scene, host, CLOSE_SEGMENT, CLOSE_BOX)
    }

    fn draw_native(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        image: &[u8],
    ) -> Result<()> {
        const STAND_SITE: u32 = 0x76364;
        const CANVAS: Rect = Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        };
        const OUTFIT_BOX: Rect = Rect {
            x: 20,
            y: 642,
            width: 60,
            height: 60,
        };
        const NATIVE_CLOSE_BOX: Rect = Rect {
            x: 1045,
            y: 636,
            width: 116,
            height: 52,
        };
        let draw_menu = |scene: &mut Scene, host: &mut dyn HostServices, segment: usize, dest: Rect| -> Result<()> {
            scene.draw(
                host,
                &NativeDraw::Frame {
                    site: MENU_SITE,
                    segment,
                    dest,
                    tint: game::TINT,
                },
            )
        };
        draw_menu(scene, host, 0, CANVAS)?;
        match self.mode {
            GalleryMode::Viewer => {
                self.draw_case(scene, host, self.case, VIEW_BOX)?;
            }
            GalleryMode::Menu => {
                if scene.has_site(STAND_SITE) {
                    if let Some(&stand_seg) = self
                        .active()
                        .portraits
                        .get(self.portrait)
                        .or_else(|| self.active().portraits.first())
                    {
                        let (w, h) = read_stand_size(image, stand_seg).unwrap_or((360, 720));
                        let dest = Rect {
                            x: 205 - (w as i32) / 2,
                            y: (720 - h as i32) / 2,
                            width: w,
                            height: h,
                        };
                        let _ = scene.draw(
                            host,
                            &NativeDraw::Frame {
                                site: STAND_SITE,
                                segment: stand_seg as usize,
                                dest,
                                tint: game::TINT,
                            },
                        );
                    }
                }
                if self.active().portraits.len() > 1 {
                    draw_menu(scene, host, 1, OUTFIT_BOX)?;
                }
                for cat_idx in 1..CATEGORIES.len() {
                    let index = cat_idx - 1;
                    let centre = TAB_CENTRE_X + TAB_STEP_X * index as i32;
                    if self.category == cat_idx {
                        draw_menu(
                            scene,
                            host,
                            2,
                            Rect {
                                x: centre - 12,
                                y: 21,
                                width: 24,
                                height: 18,
                            },
                        )?;
                    }
                    draw_menu(
                        scene,
                        host,
                        7,
                        Rect {
                            x: centre - 50,
                            y: 37,
                            width: 100,
                            height: 130,
                        },
                    )?;
                    if let Some(&icon_id) = CATEGORIES[cat_idx].portraits.first() {
                        if (1..=10).contains(&icon_id) {
                            let _ = self.draw_case(
                                scene,
                                host,
                                icon_id,
                                Rect {
                                    x: centre - 40,
                                    y: 62,
                                    width: 80,
                                    height: 80,
                                },
                            );
                        }
                    }
                }
                draw_menu(
                    scene,
                    host,
                    11,
                    Rect {
                        x: 437,
                        y: 185,
                        width: 762,
                        height: 14,
                    },
                )?;
                let bar_offset = ((self.category.saturating_sub(1)) as i32 * 45).min(320);
                draw_menu(
                    scene,
                    host,
                    12,
                    Rect {
                        x: 437 + bar_offset,
                        y: 187,
                        width: 442,
                        height: 10,
                    },
                )?;
                draw_menu(
                    scene,
                    host,
                    13,
                    Rect {
                        x: ARROW_CENTRE_X[0] - ARROW_HALF,
                        y: ARROW_CENTRE_Y - ARROW_HALF,
                        width: 32,
                        height: 32,
                    },
                )?;
                draw_menu(
                    scene,
                    host,
                    15,
                    Rect {
                        x: ARROW_CENTRE_X[1] - ARROW_HALF,
                        y: ARROW_CENTRE_Y - ARROW_HALF,
                        width: 32,
                        height: 32,
                    },
                )?;
                for row in 0..GRID_ROWS {
                    for column in 0..GRID_COLUMNS {
                        let index = row * GRID_COLUMNS + column;
                        let case = self.cell(index);
                        if case == 0 {
                            continue;
                        }
                        let centre_x = GRID_LEFT + GRID_STEP * column as i32;
                        let centre_y = GRID_TOP + GRID_STEP * row as i32;
                        draw_menu(
                            scene,
                            host,
                            3,
                            Rect {
                                x: centre_x - GRID_HALF,
                                y: centre_y - GRID_HALF,
                                width: 82,
                                height: 82,
                            },
                        )?;
                        if self.unlocked(case) {
                            let _ = self.draw_case(
                                scene,
                                host,
                                case,
                                Rect {
                                    x: centre_x - 40,
                                    y: centre_y - 40,
                                    width: 80,
                                    height: 80,
                                },
                            );
                        }
                        if self.cell_hover == index as u32 + 1 {
                            draw_menu(
                                scene,
                                host,
                                4,
                                Rect {
                                    x: centre_x - 46,
                                    y: centre_y - 46,
                                    width: 92,
                                    height: 92,
                                },
                            )?;
                        }
                    }
                }
                draw_menu(
                    scene,
                    host,
                    6,
                    Rect {
                        x: 951,
                        y: 663,
                        width: 290,
                        height: 30,
                    },
                )?;
            }
        }
        draw_menu(scene, host, 17, NATIVE_CLOSE_BOX)
    }

    /// Draw one case's picture from the icon atlas. A case outside the atlas
    /// fails in the shared image decode rather than drawing nothing.
    fn draw_case(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        case: u32,
        dest: Rect,
    ) -> Result<()> {
        let segment = usize::try_from(case).map_err(|_| {
            anyhow::anyhow!("gallery case {case} does not fit an icon-atlas segment index")
        })?;
        scene.draw(
            host,
            &NativeDraw::Frame {
                site: ICON_SITE,
                segment,
                dest,
                tint: game::TINT,
            },
        )
    }

    /// Queue the gallery's two containers through the shared image decode, so
    /// a missing or malformed `gal.tad` fails at the screen boundary the way
    /// the native load does. The menu itself draws through [`Scene`].
    pub fn load_containers(&self, host: &mut dyn HostServices, client: crysirror_core::state::ClientId) -> Result<[usize; 2]> {
        use crysirror_core::path::{Mount, VfsPath};
        let mut out = [0usize; 2];
        for (index, (rva, path)) in [
            (MENU_SITE, "pic/menu/gal.tad"),
            (ICON_SITE, "pic/icon/gal.tad"),
        ]
        .into_iter()
        .enumerate()
        {
            let path = VfsPath::new(Mount::Asset, path)?;
            let bytes = host.read(client, &path)?;
            let atlas = crate::image::decode_tad(&bytes)
                .map_err(|error| anyhow::anyhow!("{path:?} at RVA {rva:#x}: {error:#}"))?;
            out[index] = atlas.segments.len();
        }
        Ok(out)
    }
}

/// The title draw body's sub-state that shows the gallery (`0x444078` stores
/// target 2, `0x82d6` sets the title sub-state `0xc4cf5a4 = 3`).
pub const TITLE_SUBSTATE: u32 = 3;

/// Convenience for the title draw: the style the gallery's (absent) text would
/// use, so the screen's interface matches the other sub-screens.
pub const TEXT_STYLE: TextStyle = TextStyle {
    bounds: TITLE_BOX,
    size_px: TITLE_SIZE_PX,
    color: crate::render::DATA_TEXT_COLOR,
};

fn read_stand_size(image: &[u8], seg: u32) -> Option<(u32, u32)> {
    let pe = crate::text::PeImage::parse(image).ok()?;
    let base_rva = 0x0a3528u32.checked_add(seg.checked_mul(12)?)?;
    let w = f32::from_bits(pe.read_u32(image, base_rva.checked_add(4)?)?);
    let h = f32::from_bits(pe.read_u32(image, base_rva.checked_add(8)?)?);
    if (1.0..=1280.0).contains(&w) && (1.0..=720.0).contains(&h) {
        Some((w.round() as u32, h.round() as u32))
    } else {
        None
    }
}
