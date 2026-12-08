// SPDX-License-Identifier: MIT
//! The rewritten title menu (design §02.10.8, 02.10h).
//!
//! **rewritten title scene — not a restoration.** The retail title UI's
//! layout, order, wording, input and behaviour all live in the unreadable
//! engine (design §02.10.8: the title/opening start functions are not in the
//! readable code sections), so nothing here is a reconstruction. What the
//! shipped data does support:
//!
//! - the six menu items are the readable `Graphics.bsa` entries
//!   `system/title/title_menu_{start,load,config,museum,opening,quit}.bsg`
//!   (present in the retail index in that order; the item order below is the
//!   archive index order);
//! - the background is `system/title/title_base.bsg` (1,597,080 B,
//!   `BSS-Graphics` header ✅), decoded with [`decode_bsg`] (layer containers
//!   split by [`composition_parts`]) and drawn through the shared
//!   `Visual::Sprite` after `HostServices::publish_image_resource`;
//! - the menu captions are the adapter's own string table (开始/读取/设置/
//!   博物馆/开场/退出): the `bsxx.dat` text pool has zero exact matches for
//!   them, so the captions are not passed off as script text. They are plain
//!   adapter text through the shared `TextRun`/`SIMPLE_TEXT_LAYOUT` (the 09
//!   overlay seam), never a private renderer.
//! - pointer hit-testing (`title_hit.bsg`) is not established ⚠️, so the
//!   pointer is not consumed; the button bitmaps are evidence for the item
//!   set only and are not drawn.
//!
//! Input is the shared `InputFrame` with `buttons::{UP, DOWN, ENTER, ESCAPE}`:
//! directions move the cursor cyclically, confirm activates the item, cancel
//! resets the cursor and clears the diagnostic. The native key table beyond
//! `boot.lua`'s four key constants is unreadable, so this mapping is the
//! adapter's own (`SATD-bishop-title-scene`).
//!
//! Failure stays visible: a missing background/menu asset is a decorative
//! diagnostic (the text menu continues, ⊘ silent empty panel), an unreachable
//! item draws a named diagnostic with its SATD key, and the scene changes on
//! 开始 only.

use crate::archive::{BsaArchive, composition_parts};
use crate::image::{BSS_COMPOSITION_SIGNATURE, decode_bsg};
use crate::vm::{CANVAS, TEXT_FACE};
use anyhow::{Context, Result};
use crysirror_core::image_processing::RgbaImage;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AssetReader, HostServices, InputFrame, MemoryAssetReader, SIMPLE_TEXT_LAYOUT, buttons,
};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode};
use crysirror_resource::DecodeContext;
use std::sync::Arc;

/// The graphics volume the title assets live in (asset-root relative).
pub const GRAPHICS_ARCHIVE: &str = "data/Graphics.bsa";
/// The title background entry (1,597,080 B in the retail index).
pub const BACKGROUND_ASSET: &str = "system/title/title_base.bsg";

/// The shared visual slots the title menu occupies.
pub const BACKGROUND_VISUAL_BASE: u32 = 0x00D1_0000;
pub const MENU_VISUAL_BASE: u32 = 0x00D1_0100;
/// The one diagnostic line: the title menu's own message and, after the game
/// stops, the adapter's `Blocked` message.
pub const DIAGNOSTIC_VISUAL_ID: u32 = 0x00D1_0200;

const BACKGROUND_IMAGE_ID: u32 = 0x00D1_1000;
const MENU_Z: i32 = 0x2000;
const BACKGROUND_Z: i32 = 0x1000;
const DIAGNOSTIC_Z: i32 = 0x3000;
const MENU_X: i32 = 512;
const MENU_Y: i32 = 430;
const MENU_STEP: i32 = 44;
const MENU_BOUNDS: Rect = Rect {
    x: MENU_X,
    y: MENU_Y,
    width: 320,
    height: 40,
};
const MENU_SIZE_PX: u16 = 32;
const DIAGNOSTIC_BOUNDS: Rect = Rect {
    x: 64,
    y: 640,
    width: 896,
    height: 60,
};
const DIAGNOSTIC_SIZE_PX: u16 = 24;
const NORMAL_COLOR: Color = Color([0xFF, 0xFF, 0xFF, 0xFF]);
const HIGHLIGHT_COLOR: Color = Color([0xFF, 0xE0, 0x60, 0xFF]);
const DIAGNOSTIC_COLOR: Color = Color([0xFF, 0xA0, 0x50, 0xFF]);
const CURSOR: &str = "▶ ";
const NO_CURSOR: &str = "  ";

/// What one menu item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Start,
    Load,
    Config,
    Museum,
    Opening,
    Quit,
}

/// Whether the minimal rewrite serves the item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemStatus {
    Implemented,
    /// Selected but unreachable: a visible named diagnostic, no scene change.
    Disabled,
}

/// One title menu item. `asset` is the readable `Graphics.bsa` entry that
/// names the item (evidence for the item set, not a drawn bitmap); `caption`
/// is the adapter's string table entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub asset: &'static str,
    pub caption: &'static str,
    pub action: MenuAction,
    pub status: ItemStatus,
}

/// The six items, in the retail `Graphics.bsa` index order.
pub const MENU: [MenuItem; 6] = [
    MenuItem {
        asset: "system/title/title_menu_start.bsg",
        caption: "开始",
        action: MenuAction::Start,
        status: ItemStatus::Implemented,
    },
    MenuItem {
        asset: "system/title/title_menu_load.bsg",
        caption: "读取",
        action: MenuAction::Load,
        status: ItemStatus::Disabled,
    },
    MenuItem {
        asset: "system/title/title_menu_config.bsg",
        caption: "设置",
        action: MenuAction::Config,
        status: ItemStatus::Disabled,
    },
    MenuItem {
        asset: "system/title/title_menu_museum.bsg",
        caption: "博物馆",
        action: MenuAction::Museum,
        status: ItemStatus::Disabled,
    },
    MenuItem {
        asset: "system/title/title_menu_opening.bsg",
        caption: "开场",
        action: MenuAction::Opening,
        status: ItemStatus::Disabled,
    },
    MenuItem {
        asset: "system/title/title_menu_quit.bsg",
        caption: "退出",
        action: MenuAction::Quit,
        status: ItemStatus::Disabled,
    },
];

/// The event one menu tick reports to the scene manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleEvent {
    Idle,
    /// 开始 confirmed: the caller enters the Game scene at `prologue`.
    Start,
}

/// The title menu's live state.
#[derive(Debug, Default)]
pub struct TitleMenu {
    cursor: usize,
    prepared: bool,
    present: [bool; MENU.len()],
    background_layers: usize,
    diagnostic: Option<String>,
    asset_diagnostics: Vec<String>,
    drawn_cursor: Option<usize>,
    drawn_diagnostic: Option<String>,
}

impl TitleMenu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The visible named diagnostic (an unreachable item's reason), if any.
    pub fn diagnostic(&self) -> Option<&str> {
        self.diagnostic.as_deref()
    }

    /// Decorative asset diagnostics (missing/unreadable title assets): the
    /// text menu continues, the miss is recorded once.
    pub fn asset_diagnostics(&self) -> &[String] {
        &self.asset_diagnostics
    }

    /// Whether the item's `Graphics.bsa` entry was readable at prepare time.
    pub fn item_present(&self, index: usize) -> Option<bool> {
        self.present.get(index).copied()
    }

    /// One owner tick: prepare once, move the cursor, activate, cancel, draw
    /// the changed menu layers through the shared surface.
    pub fn tick(
        &mut self,
        client: ClientId,
        input: InputFrame,
        host: &mut dyn HostServices,
    ) -> Result<TitleEvent> {
        if !self.prepared {
            self.prepare(client, host)?;
        }
        let pressed = input.buttons_pressed;
        if pressed & buttons::UP != 0 {
            self.cursor = (self.cursor + MENU.len() - 1) % MENU.len();
        }
        if pressed & buttons::DOWN != 0 {
            self.cursor = (self.cursor + 1) % MENU.len();
        }
        let mut event = TitleEvent::Idle;
        if pressed & buttons::ENTER != 0 {
            let item = MENU[self.cursor];
            match item.action {
                MenuAction::Start => event = TitleEvent::Start,
                action => {
                    self.diagnostic = Some(format!(
                        "title menu item `{}` is unreachable in the rewritten title scene: {} \
                         (SATD-bishop-title-scene)",
                        item.caption,
                        unreachable_reason(action)
                    ));
                }
            }
        }
        if pressed & buttons::ESCAPE != 0 {
            self.cursor = 0;
            self.diagnostic = None;
        }
        self.redraw(client, host)?;
        Ok(event)
    }

    /// Removes the title layers (the scene left `Title`). The next
    /// [`TitleMenu::tick`] re-prepares from scratch.
    pub fn hide(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        let mut commands: Vec<Command> = (0..self.background_layers)
            .map(|layer| Command::RemoveVisual {
                id: BACKGROUND_VISUAL_BASE + layer as u32,
            })
            .collect();
        commands.extend((0..MENU.len()).map(|index| Command::RemoveVisual {
            id: MENU_VISUAL_BASE + index as u32,
        }));
        commands.push(Command::RemoveVisual {
            id: DIAGNOSTIC_VISUAL_ID,
        });
        host.submit(client, &commands)
            .context("Bishop title menu removes its layers")?;
        self.prepared = false;
        self.background_layers = 0;
        self.present = [false; MENU.len()];
        self.diagnostic = None;
        self.drawn_cursor = None;
        self.drawn_diagnostic = None;
        Ok(())
    }

    /// Reads `Graphics.bsa` once: the item set, and the decoded background
    /// layers published through the shared image surface.
    fn prepare(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        self.prepared = true;
        let archive = match open_graphics(client, host) {
            Ok(archive) => archive,
            Err(error) => {
                self.asset_diagnostics.push(format!(
                    "title assets: `{GRAPHICS_ARCHIVE}` cannot be read: {error:#}; the text menu \
                     continues (SATD-bishop-title-scene)"
                ));
                return Ok(());
            }
        };
        for (index, item) in MENU.iter().enumerate() {
            self.present[index] = archive.entry(item.asset).is_some();
            if !self.present[index] {
                self.asset_diagnostics.push(format!(
                    "title menu item `{}`: `{}` is not in the `{GRAPHICS_ARCHIVE}` index; the \
                     text item stays (decorative) (SATD-bishop-title-scene)",
                    item.caption, item.asset
                ));
            }
        }
        let mut commands = Vec::new();
        match self.read_background(client, &archive, host) {
            Ok(mut layers) => {
                self.background_layers = layers.len();
                commands.append(&mut layers);
            }
            Err(error) => self.asset_diagnostics.push(format!(
                "title background `{BACKGROUND_ASSET}`: {error:#}; the text menu continues \
                 (decorative) (SATD-bishop-title-scene)"
            )),
        }
        if !commands.is_empty() {
            host.submit(client, &commands)
                .context("Bishop title menu shows its background")?;
        }
        Ok(())
    }

    /// Decodes the background (splitting a `BSS-Composition` container) and
    /// publishes each layer as a shared image resource.
    fn read_background(
        &self,
        client: ClientId,
        archive: &BsaArchive,
        host: &mut dyn HostServices,
    ) -> Result<Vec<Command>> {
        let bytes = archive
            .read(BACKGROUND_ASSET)
            .with_context(|| format!("cannot read `{BACKGROUND_ASSET}`"))?;
        let parts = if bytes.starts_with(BSS_COMPOSITION_SIGNATURE) {
            composition_parts(&bytes).context("title background composition layers")?
        } else {
            vec![0..bytes.len()]
        };
        let canvas = Rect {
            x: 0,
            y: 0,
            width: CANVAS[0],
            height: CANVAS[1],
        };
        let mut commands = Vec::with_capacity(parts.len());
        for (layer, range) in parts.iter().enumerate() {
            let surface = decode_bsg(&bytes[range.clone()])
                .with_context(|| format!("title background layer {layer}"))?;
            surface.validate()?;
            let image = RgbaImage::new(
                client,
                [surface.width, surface.height],
                Arc::from(surface.rgba),
            )?;
            let published = host
                .publish_image_resource(
                    client,
                    BACKGROUND_IMAGE_ID + layer as u32,
                    Arc::new(image),
                )
                .with_context(|| format!("title background layer {layer} publication"))?;
            commands.push(Command::PutVisual {
                id: BACKGROUND_VISUAL_BASE + layer as u32,
                node: VisualNode {
                    z: BACKGROUND_Z + layer as i32,
                    visual: Visual::Sprite(Sprite {
                        asset: published.path,
                        bounds: canvas,
                        tint: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                    }),
                },
            });
        }
        Ok(commands)
    }

    /// Draws the six text items and the diagnostic line when they changed.
    fn redraw(&mut self, client: ClientId, host: &mut dyn HostServices) -> Result<()> {
        if self.drawn_cursor == Some(self.cursor) && self.drawn_diagnostic == self.diagnostic {
            return Ok(());
        }
        let mut commands = Vec::with_capacity(MENU.len() + 1);
        for (index, item) in MENU.iter().enumerate() {
            let selected = index == self.cursor;
            commands.push(Command::PutVisual {
                id: MENU_VISUAL_BASE + index as u32,
                node: VisualNode {
                    z: MENU_Z,
                    visual: Visual::Text(TextRun {
                        text: format!(
                            "{}{}",
                            if selected { CURSOR } else { NO_CURSOR },
                            item.caption
                        ),
                        font: TEXT_FACE.to_owned(),
                        size_px: MENU_SIZE_PX,
                        bounds: Rect {
                            y: MENU_BOUNDS.y + index as i32 * MENU_STEP,
                            ..MENU_BOUNDS
                        },
                        color: if selected {
                            HIGHLIGHT_COLOR
                        } else {
                            NORMAL_COLOR
                        },
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            });
        }
        match &self.diagnostic {
            Some(message) => commands.push(Command::PutVisual {
                id: DIAGNOSTIC_VISUAL_ID,
                node: VisualNode {
                    z: DIAGNOSTIC_Z,
                    visual: Visual::Text(TextRun {
                        text: message.clone(),
                        font: TEXT_FACE.to_owned(),
                        size_px: DIAGNOSTIC_SIZE_PX,
                        bounds: DIAGNOSTIC_BOUNDS,
                        color: DIAGNOSTIC_COLOR,
                        layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                    }),
                },
            }),
            None if self.drawn_diagnostic.is_some() => commands.push(Command::RemoveVisual {
                id: DIAGNOSTIC_VISUAL_ID,
            }),
            None => {}
        }
        host.submit(client, &commands)
            .context("Bishop title menu draws its text layers")?;
        self.drawn_cursor = Some(self.cursor);
        self.drawn_diagnostic = self.diagnostic.clone();
        Ok(())
    }
}

/// The named reason an item is unreachable in the minimal rewrite.
fn unreachable_reason(action: MenuAction) -> &'static str {
    match action {
        MenuAction::Start => "the start item is implemented",
        MenuAction::Load => {
            "`OutputData`/`InputData` have no recovered contract and the session holds no \
             storage surface (SATD-bishop-save)"
        }
        MenuAction::Config => {
            "the engine configuration UI is not in the readable image; \
             `system_config_ex.layout` is configuration/museum layout text, not the title"
        }
        MenuAction::Museum => {
            "the museum engine is not decoded; `bgv_layout`/`museum_buex_layout` are layout \
             text only"
        }
        MenuAction::Opening => {
            "`data/movie/op.mpg` exists but the movie playback mapping is not landed; the `0x37` \
             skip rule does not stand in for watching the opening"
        }
        MenuAction::Quit => {
            "window/session close belongs to the host; `VmAdapter::request_close` is the \
             host-to-VM direction"
        }
    }
}

/// Opens `Graphics.bsa` through the bishops own index reader (`FileSystem`
/// exposes whole-file reads only; the volume is read once per prepare).
fn open_graphics(client: ClientId, host: &mut dyn HostServices) -> Result<BsaArchive> {
    let path = VfsPath::new(Mount::Asset, GRAPHICS_ARCHIVE)?;
    let bytes = host
        .read(client, &path)
        .with_context(|| format!("Bishop asset `{GRAPHICS_ARCHIVE}`"))?;
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
    let context = DecodeContext::new(client);
    BsaArchive::open(source, &context)
        .with_context(|| format!("Bishop `{GRAPHICS_ARCHIVE}` index"))
}
