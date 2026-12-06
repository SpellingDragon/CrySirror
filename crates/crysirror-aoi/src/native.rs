//! The native task layer above the scripts: `GameStart` and `Title`.
//!
//! `0x409d32` calls `_AgsTaskAllocChild@20(work, "Title", 0x60, 0x409d74, &out)`
//! and the title images live in that routine's literal pool (`0x469b4`–`0x46b44`),
//! which no script string heap references. This module reproduces the two
//! native tasks that a boot needs, in the order the binary starts them:
//!
//! 1. `GameStart` — `0x422ce0` allocates the task and `0x422d72` calls
//!    `0x402334(work, "pro.box", 0, 0)`, so [`game_start`] opens
//!    `pro.box/pro00.txt` through the same mount a script call uses;
//! 2. `Title` — `0x409d51` allocates it and `_AgsTaskChangeNext@4` rewrites the
//!    per-frame entry through four segments (03.11 design gate, §1):
//!    scroll `0x409d92`, background `0x409eaf`, assembly `0x409f11` and poll
//!    `0x40a1a9`. [`TitleTask`] is that chain: one segment step per host frame,
//!    the scroll repainting the same `PutVisual` id with `PointAdjust(0, n*10)`
//!    until `PointGetY >= 0x1e0` (480 px, 48 frames).
//!
//! The assembly creates `tit_a01`..`a04`, adds `tit_a02` only when
//! `ground+0x19e == 0` and `tit_a05` only when `ground+0x1a1 != 0`, and skips
//! the seven `<k0s4>*` debug entries because `_AgsDebugIs()` is false in the
//! retail build. Each created sprite becomes a panel entry bound to one poll
//! slot, in the design gate's frozen order (`+0x04`..`+0x14`). The poll
//! segment dispatches the hit entry's action; only `GameStart` and
//! `_AgsexSystemEnd` have a host meaning here, the other three fail by name.

use anyhow::{Context, Result, bail};
use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::service::HostServices;
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode};

use crate::archive::Mount;
use crate::ui::{Ground, MenuAction, UiPanel};
use crate::vm::{InputState, WAIT_TRG_MASK};

/// Title-task entries, in literal-pool order (`0x469b4`–`0x46b44`).
pub const TITLE_ENTRIES: [&str; 29] = [
    "tit_a00.iph",
    "tit_a01.iph",
    "tit_a02.iph",
    "tit_a03.iph",
    "tit_a04.iph",
    "tit_a05.iph",
    "tit_b00.iph",
    "tit_b01.iph",
    "tit_b02.iph",
    "tit_b03.iph",
    "tit_b04.iph",
    "tit_b05.iph",
    "tit_b06.iph",
    "tit_b07.iph",
    "tit_b08.iph",
    "tit_b09.iph",
    "tit_b10.iph",
    "tit_b11.iph",
    "tit_b12.iph",
    "tit_b13.iph",
    "tit_b14.iph",
    "tit_b15.iph",
    "tit_b16.iph",
    "tit_b17.iph",
    "tit_b18.iph",
    "tit_b19.iph",
    "tit_b20.iph",
    "tit_b21.iph",
    "logoani.iph",
];

/// Container and entry the `GameStart` task opens (`0x422d72`).
pub const BOOT_CONTAINER: &str = "pro.box";
pub const BOOT_ENTRY: &str = "pro00.txt";

/// The territory the scroll segment creates (`_AgsTerritoryCreat(640,1440)`).
pub const TERRITORY_WIDTH: u32 = 640;
pub const TERRITORY_HEIGHT: u32 = 1440;

/// One `_AgsTerritoryPointAdjust(0, n * 10)` per scroll frame.
pub const SCROLL_STEP: i32 = 10;

/// `_AgsTerritoryPointGetY(territory) >= 0x1e0` ends the scroll: 480 px in
/// 48 frames of 10 px.
pub const SCROLL_LIMIT: i32 = 0x1e0;

/// The title buttons the assembly creates, in `0x409f11` call order.
///
/// The five poll slots `+0x04`..`+0x14` are bound in this order: the first
/// entry is `GameStart` (the leaf's positive anchor), and the conditional
/// fifth entry is the omake menu, which only a save flag opens. The order of
/// the binding is the adapter's reading of the frozen dispatch table; the
/// native `0x4211c0(entry, i)` jump table itself is not decoded.
pub const TITLE_BUTTONS: [(&str, MenuAction); 5] = [
    ("tit_a01.iph", MenuAction::GameStart),
    ("tit_a02.iph", MenuAction::GameSave),
    ("tit_a03.iph", MenuAction::SystemWnd),
    ("tit_a04.iph", MenuAction::SystemEnd),
    ("tit_a05.iph", MenuAction::OmkMain),
];

/// One drawn title frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleFrame {
    pub entry: String,
    pub width: u32,
    pub height: u32,
}

/// Which of the four title segments runs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlePhase {
    /// `0x409d92` → `0x409e59`: the 640x1440 territory scrolls 48 frames.
    Scroll,
    /// `0x409eaf`: the `tit_b*0.iph` scenery pair.
    Background,
    /// `0x409f11`: `tit_b*1.iph`, the five title buttons and the panel.
    Assemble,
    /// `0x40a1a9`: `_MTaskAgsexButtonRun` and the dispatch table.
    Poll,
}

impl TitlePhase {
    pub fn code(self) -> u8 {
        match self {
            Self::Scroll => 0,
            Self::Background => 1,
            Self::Assemble => 2,
            Self::Poll => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Scroll),
            1 => Some(Self::Background),
            2 => Some(Self::Assemble),
            3 => Some(Self::Poll),
            _ => None,
        }
    }
}

/// One title task frame's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleTick {
    /// The segment advanced or is waiting; the session stays up.
    Waiting,
    /// The poll segment hit an entry whose confirm trigger fired.
    Dispatched(MenuAction),
}

/// The scrolling territory: one scene node re-published under a stable id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Territory {
    /// Scene id the scroll repaints (`SceneState` replaces by id).
    pub id: u32,
    /// Bare archive entry `_AgsTerritoryPaint` named.
    pub entry: String,
    /// Capability path the node publishes (`__aoi/<stem>/<entry>`).
    pub asset: VfsPath,
    pub width: u32,
    pub height: u32,
    /// `_AgsTerritoryPointGetY`: n * 10 after n adjustments, drawn as `-y`.
    pub offset: i32,
}

/// `GameStart`: the script `0x422ce0` allocates the task for.
pub fn game_start(mount: &Mount) -> Result<crate::archive::Script> {
    mount.script(BOOT_CONTAINER, BOOT_ENTRY)
}

/// Scroll segment start: draw the first present title entry.
///
/// The paint call names `tit_a00.iph`; a copy missing it falls back to the
/// next literal-pool entry because the full native draw order inside
/// `0x409d74` is not established. Fails by name when the copy carries none of
/// the literal-pool entries, so a missing title is never reported as drawn.
pub fn boot_title(
    mount: &Mount,
    host: &mut dyn HostServices,
    client: ClientId,
    id: u32,
) -> Result<TitleFrame> {
    let mut missing = Vec::new();
    for entry in TITLE_ENTRIES {
        let bytes = match mount.read(entry) {
            Ok(bytes) => bytes,
            Err(_) => {
                missing.push(entry);
                continue;
            }
        };
        let asset = mount
            .asset_path(entry)
            .with_context(|| format!("title asset path {entry}"))?;
        let surface = crate::media::load_image(entry, &bytes)
            .with_context(|| format!("title entry {entry}"))?;
        let node = VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: surface.width,
                    height: surface.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(client, &[Command::PutVisual { id, node }])?;
        return Ok(TitleFrame {
            entry: entry.to_string(),
            width: surface.width,
            height: surface.height,
        });
    }
    bail!(
        "the title task found none of its {} literal-pool entries (first: {})",
        TITLE_ENTRIES.len(),
        missing.first().copied().unwrap_or("none")
    )
}

/// The `Title` task's four-segment chain, one segment step per host frame.
pub struct TitleTask {
    phase: TitlePhase,
    ground: Ground,
    panel: UiPanel,
    territory: Territory,
    /// `PointAdjust` frames executed, 48 when the scroll ends.
    scroll_frames: u32,
    dispatched: Option<MenuAction>,
}

impl TitleTask {
    /// `0x409d92`: BGM, territory, paint, transition and panel init, then the
    /// scroll segment is ready for its first adjustment.
    pub fn start(
        mount: &Mount,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
    ) -> Result<Self> {
        let frame = boot_title(mount, host, client, id)?;
        // `_AgsSoundBgmPlay(2)`, `_AgsTerritoryChangeEffect(0xb,0xffff)` and
        // `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)` are
        // recorded without a dispatch: a BGM track has no derivable asset
        // path, the transition catalogue is not modelled, and which entry
        // event plays which panel sound is not established.
        log::warn!(
            "aoi title: BGM track 2, transition 0xb and panel sounds se003.wav/se004a.wav \
             are recorded without a dispatch"
        );
        let asset = mount.asset_path(&frame.entry)?;
        Ok(Self {
            phase: TitlePhase::Scroll,
            ground: Ground::default(),
            panel: UiPanel::default(),
            territory: Territory {
                id,
                entry: frame.entry,
                asset,
                width: frame.width,
                height: frame.height,
                offset: 0,
            },
            scroll_frames: 0,
            dispatched: None,
        })
    }

    pub fn phase(&self) -> TitlePhase {
        self.phase
    }

    pub fn scroll_frames(&self) -> u32 {
        self.scroll_frames
    }

    pub fn ground(&self) -> &Ground {
        &self.ground
    }

    pub fn ground_mut(&mut self) -> &mut Ground {
        &mut self.ground
    }

    pub fn panel(&self) -> &UiPanel {
        &self.panel
    }

    pub fn territory(&self) -> &Territory {
        &self.territory
    }

    pub fn dispatched(&self) -> Option<MenuAction> {
        self.dispatched
    }

    /// Rebuild a snapshot's title task; `vm::Machine::restore` validated it.
    pub(crate) fn from_parts(
        phase: TitlePhase,
        scroll_frames: u32,
        territory: Territory,
        ground: Ground,
        panel: UiPanel,
        dispatched: Option<MenuAction>,
    ) -> Self {
        Self {
            phase,
            ground,
            panel,
            territory,
            scroll_frames,
            dispatched,
        }
    }

    /// Run one frame of the segment the chain is in.
    pub fn tick(
        &mut self,
        input: &InputState,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
        next_id: &mut u32,
    ) -> Result<TitleTick> {
        match self.phase {
            TitlePhase::Scroll => {
                self.scroll_frames += 1;
                self.territory.offset = self.scroll_frames as i32 * SCROLL_STEP;
                let node = VisualNode {
                    z: 0,
                    visual: Visual::Sprite(Sprite {
                        asset: self.territory.asset.clone(),
                        bounds: Rect {
                            x: 0,
                            y: -self.territory.offset,
                            width: self.territory.width,
                            height: self.territory.height,
                        },
                        tint: Color([255, 255, 255, 255]),
                    }),
                };
                host.submit(
                    client,
                    &[Command::PutVisual {
                        id: self.territory.id,
                        node,
                    }],
                )?;
                if self.territory.offset >= SCROLL_LIMIT {
                    self.phase = TitlePhase::Background;
                }
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Background => {
                // `0x409eaf`: the pair is selected by ground+0x58 (0/1/2).
                let entry = format!("tit_b{}0.iph", self.ground.scenery());
                submit_entry(host, mount, client, &entry, 0, 0, 1, *next_id)?;
                *next_id += 1;
                self.phase = TitlePhase::Assemble;
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Assemble => {
                // `0x409f11`: scene backdrop, the five buttons, the panel.
                let entry = format!("tit_b{}1.iph", self.ground.scenery());
                submit_entry(host, mount, client, &entry, 0, 0, 1, *next_id)?;
                *next_id += 1;
                let mut cursor = 0i32;
                for (entry, action) in TITLE_BUTTONS {
                    let enabled = match action {
                        MenuAction::GameSave => self.ground.second_button_enabled(),
                        MenuAction::OmkMain => self.ground.omake_button_enabled(),
                        _ => true,
                    };
                    if !enabled {
                        continue;
                    }
                    let (width, height) =
                        submit_entry(host, mount, client, entry, 0, cursor, 2, *next_id)?;
                    *next_id += 1;
                    self.panel.bind(
                        entry.to_string(),
                        action,
                        Rect {
                            x: 0,
                            y: cursor,
                            width,
                            height,
                        },
                    )?;
                    cursor += height as i32;
                }
                // `_AgsDebugIs()` is false in the retail build, so the seven
                // `<k0s4>*` debug entries are not added.
                self.panel.mark_assembled();
                self.phase = TitlePhase::Poll;
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Poll => {
                // `_MTaskAgsexButtonRun(panel, &out)`: the entry under the
                // pointer. The confirm trigger is the wait predicate's trigger
                // mask; which key bit that is stays open (design gate §7).
                let (x, y) = input.mouse();
                let Some(action) = self.panel.hit(x, y) else {
                    return Ok(TitleTick::Waiting);
                };
                if input.trg() & WAIT_TRG_MASK == 0 || self.dispatched.is_some() {
                    return Ok(TitleTick::Waiting);
                }
                self.dispatched = Some(action);
                Ok(TitleTick::Dispatched(action))
            }
        }
    }
}

/// Decode one title entry through the shared decoder and submit its node.
fn submit_entry(
    host: &mut dyn HostServices,
    mount: &Mount,
    client: ClientId,
    entry: &str,
    x: i32,
    y: i32,
    z: i32,
    id: u32,
) -> Result<(u32, u32)> {
    let bytes = mount
        .read(entry)
        .with_context(|| format!("title entry {entry}"))?;
    let asset = mount
        .asset_path(entry)
        .with_context(|| format!("title asset path {entry}"))?;
    let surface =
        crate::media::load_image(entry, &bytes).with_context(|| format!("title entry {entry}"))?;
    let node = VisualNode {
        z,
        visual: Visual::Sprite(Sprite {
            asset,
            bounds: Rect {
                x,
                y,
                width: surface.width,
                height: surface.height,
            },
            tint: Color([255, 255, 255, 255]),
        }),
    };
    host.submit(client, &[Command::PutVisual { id, node }])?;
    Ok((surface.width, surface.height))
}

/// Capability path from a snapshot's relative spelling (`AOIVMS2` restore).
pub(crate) fn asset_from_relative(relative: &str) -> Result<VfsPath> {
    VfsPath::new(Capability::Asset, relative).with_context(|| format!("asset path {relative}"))
}
