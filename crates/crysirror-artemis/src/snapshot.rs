//! Versioned Artemis session snapshot: the envelope and the serializable
//! record set.
//!
//! The snapshot carries the state the native engine itself keeps outside the
//! Lua heap: the script stack (each frame by source and cursor), the native
//! variable table, the declarative layer tree and the tag/flag records the
//! handlers write. It never carries a device handle: sprite nodes keep a
//! mount-relative asset path, text nodes keep their run description, and the
//! shared renderer resolves both again from the mounted pack.
//!
//! What is deliberately absent, and why:
//!
//! * the Lua heap (`Machine::lua`) — the framework scripts and their closures
//!   are rebuilt by the boot chain; the native save does not carry them either
//!   and a restored session applies its variables and cursors on top;
//! * host facts (`InputFrame`, the previous button mask, the step clock) — the
//!   next `step` supplies them;
//! * worker tickets (audio/font/image preparation, the civil-clock query) —
//!   [`crate::vm::Machine::snapshot_bytes`] refuses a snapshot while one is
//!   live, because a ticket is a host resource no file may name.
//!
//! The envelope is `ARTMSNAP`, a little-endian schema word, the payload length
//! and a JSON payload. The schema is bumped whenever a field's meaning changes:
//! a reader never reinterprets an older payload, it refuses it by name.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::bindings::BindingsSave;
use crate::host_map::NativeEvent;
use crate::vm::{
    ActiveTransition, Animation, Boot, CallbackRecord, ClockWait, GlyphRecord, LayerEvent,
    MacroTag, MessageLayoutSpec, MessageText, OpenLink, OpenRuby, PropertySheet, SceneTweenParam,
    Slider, TextLink, Tween,
};

/// Envelope magic.
pub const MAGIC: [u8; 8] = *b"ARTMSNAP";

/// Snapshot schema. Only this value is written and read.
pub const SCHEMA: u32 = 1;

/// One script frame: the pack entry and the item cursor. The item list itself
/// is re-parsed from the pack on restore, which is what keeps script bytes out
/// of the snapshot and makes the file small.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameSave {
    pub source: String,
    pub at: u32,
}

/// The node a layer published, as values: sprite assets stay mount-relative.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeSave {
    pub z: i32,
    pub visual: VisualSave,
}

/// [`crysirror_core::state::Visual`] without its non-serializable `VfsPath`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VisualSave {
    Text {
        text: String,
        font: String,
        size_px: u16,
        bounds: [i32; 4],
        color: [u8; 4],
        layout_profile: String,
    },
    Sprite {
        /// `Mount` code: 0 asset, 1 save, 2 cache.
        mount: u8,
        asset: String,
        bounds: [i32; 4],
        tint: [u8; 4],
    },
}

/// One retained layer node.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerSave {
    pub handle: u32,
    pub z: i32,
    pub node: Option<NodeSave>,
    pub properties: PropertySheet,
    pub text: MessageText,
}

/// One `scetween` track. `SceneTween::ease` is a `&'static str` into
/// [`crate::host_map::SCETWEEN_EASES`]; the snapshot stores the name and the
/// restore looks it up again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneTweenSave {
    pub param: SceneTweenParam,
    pub entire: bool,
    pub ease: String,
    pub diff: f32,
    pub time: i32,
    pub delay: i32,
    pub random_delay: bool,
}

/// The four message-container transition lists.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageTransitionsSave {
    pub enter: Vec<SceneTweenSave>,
    pub exit: Vec<SceneTweenSave>,
    pub show: Vec<SceneTweenSave>,
    pub hide: Vec<SceneTweenSave>,
}

/// The renderer backlog transition lists.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacklogTransitionsSave {
    pub down_in: Vec<SceneTweenSave>,
    pub down_out: Vec<SceneTweenSave>,
    pub up_in: Vec<SceneTweenSave>,
    pub up_out: Vec<SceneTweenSave>,
}

/// The whole adapter-owned session.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Start-up contract the snapshot was taken under; a restore refuses a
    /// snapshot from a different boot script or stage.
    pub boot: Boot,
    pub frames: Vec<FrameSave>,
    pub bindings: BindingsSave,
    pub layers: Vec<(String, LayerSave)>,
    pub layer_aliases: BTreeMap<String, String>,
    pub image_misses: Vec<String>,
    pub next_layer_handle: u32,
    pub next_layer_z: i32,
    pub ruby: Option<OpenRuby>,
    pub input_avoid_until: u64,
    pub unison_deadline: Option<u64>,
    pub sliders: BTreeMap<String, Slider>,
    pub backlog_layer: Option<String>,
    pub font_stacks: BTreeMap<String, Vec<BTreeMap<String, String>>>,
    pub default_font: BTreeMap<String, String>,
    pub links: BTreeMap<String, Vec<TextLink>>,
    pub open_link: Option<OpenLink>,
    pub links_enabled: bool,
    pub macros: BTreeMap<String, MacroTag>,
    /// `BTreeMap<(source, label), count>` flattened for JSON.
    pub loop_counts: Vec<(String, String, u64)>,
    pub message_layer: Option<String>,
    pub message_layers: Vec<String>,
    pub message_layer_modes: BTreeMap<String, i32>,
    pub message_transitions: BTreeMap<String, MessageTransitionsSave>,
    pub backlog_transitions: BacklogTransitionsSave,
    pub message_layouts: BTreeMap<String, MessageLayoutSpec>,
    pub glyphs: BTreeMap<String, GlyphRecord>,
    pub animations: BTreeMap<String, Animation>,
    pub flags: crate::vm::TagFlags,
    /// `BTreeMap<(event, selector), record>` flattened for JSON.
    pub callbacks: Vec<(NativeEvent, i64, CallbackRecord)>,
    /// `BTreeMap<(event, layer id), record>` flattened for JSON.
    pub layer_events: Vec<(NativeEvent, String, LayerEvent)>,
    pub detached_sheets: BTreeMap<String, PropertySheet>,
    pub text_container_records: BTreeMap<String, PropertySheet>,
    pub tweens: Vec<Tween>,
    pub tween_set: bool,
    pub deferred_tweens: Vec<Tween>,
    pub omit_blank_line: bool,
    pub hover: Option<String>,
    pub caption: String,
    pub fonts: BTreeMap<String, String>,
    pub label: String,
    pub item_index: u64,
    pub queued_index: u64,
    pub now: u64,
    pub frame: u64,
    pub click_wait: bool,
    pub clock_wait: Option<ClockWait>,
    pub transition: Option<crate::vm::Transition>,
    #[serde(default)]
    pub active_transition: Option<ActiveTransition>,
    pub halted: bool,
    pub exited: bool,
}

/// Encodes one session behind the versioned envelope.
pub fn encode(session: &Session) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(session).context("artemis snapshot payload")?;
    let length = u32::try_from(payload.len()).context("artemis snapshot payload length")?;
    let mut out = Vec::with_capacity(16 + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&SCHEMA.to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decodes and validates the envelope and the whole payload.
///
/// Every check happens before the caller sees a value, so a truncated,
/// foreign or wrong-schema snapshot never reaches live state.
pub fn decode(bytes: &[u8]) -> Result<Session> {
    ensure!(
        bytes.len() >= 16,
        "artemis snapshot is {} bytes, shorter than the 16-byte header",
        bytes.len()
    );
    ensure!(
        bytes[..8] == MAGIC,
        "artemis snapshot magic {:02x?} is not `ARTMSNAP`",
        &bytes[..8]
    );
    let schema = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    ensure!(
        schema == SCHEMA,
        "artemis snapshot schema {schema} is not {SCHEMA}; an older or newer payload is \
         never reinterpreted"
    );
    let length = u32::from_le_bytes(bytes[12..16].try_into().expect("4 bytes")) as usize;
    ensure!(
        bytes.len() == 16 + length,
        "artemis snapshot payload is {} bytes, the header says {length}",
        bytes.len() - 16
    );
    let session = serde_json::from_slice(&bytes[16..]).context("artemis snapshot payload")?;
    Ok(session)
}
