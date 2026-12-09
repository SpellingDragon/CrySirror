// SPDX-License-Identifier: MPL-2.0
//! The draw-side object graph and the per-frame `DrawList`.
//!
//! The title path reaches the screen through `root.getGraphicsManager()`
//! (`0x4265C0`), `root.queryTextUI` (`0x427320`) and `root.queryUI` (`0x4272D0`):
//! the scripts draw into a `GraphicsManager`, optionally redirect it into a
//! cache graphics object, and the native renderer presents whatever the frame
//! left behind. The port models the same objects as Boa objects whose native
//! methods write a **per-frame draw list** rather than calling the host per
//! draw; [`DrawState::commit`] then sends one `PutVisual`/`RemoveVisual` diff
//! through `host.submit`.
//!
//! What each call means here is the part of its native contract that is read:
//!
//! * text methods (`drawText`, `drawCharText`, `drawTextRange`) become
//!   [`Visual::Text`] with the target range as bounds and the font/layout from
//!   the caller; the commit resolves each font name against the host font
//!   library (`resolve_text_face`), substituting the host `default` face
//!   after a logged replacement when the name has no published alias;
//! * `createCacheGraphics` returns an op-list cache: drawing into it records
//!   the same operations, a cache `draw` replays them translated, and a cache
//!   `drawStretchParts` over a single picture record becomes one stretched
//!   [`Visual::Sprite`];
//! * `fill`/`fillRange` have no `Visual` variant of their own: the adapter
//!   uploads one self-owned 1×1 white PNG through
//!   `HostServices::upload_encoded_image` on the first fill of the session,
//!   keeps the returned asset path, and every call becomes a [`Visual::Sprite`]
//!   over the target rect whose `tint` is the call's colour — the shared tint
//!   multiply of an opaque white texel is the solid range, so the fill is a
//!   composition of shared capabilities and not a second renderer;
//! * `drawParts`, `setColor` and the other pixel effects of a cache belong to
//!   the unread pixel semantics (`docs/native-api/srpgstudio.md`), so they
//!   fail by name too.
//!
//! The objects are built per call and reach the shared state through a
//! thread-local lend, because a Boa native closure cannot capture an `Rc`. The
//! lend is exclusive and `!Send` exactly like the script host's host lend.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue, NativeFunction};
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::object::JsObject;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, SIMPLE_TEXT_LAYOUT, UNWRAPPED_TEXT_LAYOUT},
    state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode},
};

/// One drawing operation of the current frame.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Text(TextRun),
    Sprite(Sprite),
    Fill(Fill),
}

/// One solid range: the call's target rect and colour.
///
/// Both `fill(x)` and `fillRange(x, y, width, height, color, alpha)` reduce to
/// one of these; [`DrawState::commit`] turns it into a sprite over the fill
/// asset.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fill {
    bounds: Rect,
    color: Color,
}

impl Op {
    /// `(kind, name)` the stable object id is derived from.
    ///
    /// A fill's name is its rect, not its colour: a fade step over the same
    /// rect keeps its id and updates the node, while two fills at the same rect
    /// in one frame are told apart by the occurrence counter.
    fn named(&self) -> (&'static str, String) {
        match self {
            Op::Text(run) => ("text", run.text.clone()),
            Op::Sprite(sprite) => ("sprite", sprite.asset.relative().to_string()),
            Op::Fill(fill) => (
                "fill",
                format!(
                    "{},{},{},{}",
                    fill.bounds.x, fill.bounds.y, fill.bounds.width, fill.bounds.height
                ),
            ),
        }
    }
}

/// One cache graphics object: width/height and the operations drawn into it.
#[derive(Debug)]
struct Cache {
    width: i32,
    height: i32,
    ops: Vec<Op>,
}

/// The frame's draw list and the last committed visual set.
#[derive(Debug)]
pub struct DrawState {
    /// The game area `fill(color)` covers; the value `Config::screen` declares
    /// and `root.getGameAreaWidth/Height` answer with.
    screen: [u32; 2],
    /// Screen operations of the frame being built.
    ops: Vec<Op>,
    /// Render-target stack: empty is the screen, the top cache id receives the
    /// next operation (`setRenderCache` / `resetRenderCache`).
    target: Vec<u32>,
    caches: BTreeMap<u32, Cache>,
    next_cache: u32,
    /// Visuals of the last committed frame, keyed by the stable object id.
    committed: BTreeMap<u32, VisualNode>,
    /// Frames committed with at least one command.
    commits: u64,
    /// The uploaded fill asset, once the first fill committed.
    fill_asset: Option<VfsPath>,
}

impl DrawState {
    /// A draw state for a game area of `screen` pixels.
    pub fn new(screen: [u32; 2]) -> Self {
        Self {
            screen,
            ops: Vec::new(),
            target: Vec::new(),
            caches: BTreeMap::new(),
            next_cache: 0,
            committed: BTreeMap::new(),
            commits: 0,
            fill_asset: None,
        }
    }

    /// Start a frame: the previous frame's operations are not inherited.
    pub fn begin_frame(&mut self) {
        self.ops.clear();
        self.target.clear();
    }

    /// Committed frames so far.
    pub fn commits(&self) -> u64 {
        self.commits
    }

    /// The visuals the last commit left on screen.
    pub fn visuals(&self) -> &BTreeMap<u32, VisualNode> {
        &self.committed
    }

    /// Append one operation to the current render target.
    fn push(&mut self, op: Op) -> Result<()> {
        match self.target.last() {
            None => self.ops.push(op),
            Some(id) => {
                let cache = self
                    .caches
                    .get_mut(id)
                    .ok_or_else(|| anyhow!("srpgstudio draw: cache {id} is not open"))?;
                if op.bounds_fits(cache.width, cache.height) {
                    cache.ops.push(op);
                } else {
                    // The native renderer clips; the op list has no clipping
                    // plane yet, so an out-of-cache draw is a named failure
                    // instead of silently leaving the cache.
                    bail!(
                        "srpgstudio draw: an operation outside the {0}x{1} cache is not clipped by \
                         this port yet",
                        cache.width,
                        cache.height
                    );
                }
            }
        }
        Ok(())
    }

    /// Commit the frame as one visual diff, or keep the previous frame when
    /// nothing was drawn.
    ///
    /// Returns whether a submit carried commands. A frame with no operations
    /// is not submitted at all: the previous frame stays on screen, which is
    /// the design's "空帧不提交（保留上一帧）" rule.
    ///
    /// Text faces are resolved here, once per distinct name: a host that does
    /// not publish the engine name draws with its `default` face after a
    /// logged substitution. A host without a font library fails by name, and
    /// nothing is submitted.
    pub fn commit(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<bool> {
        if self.ops.is_empty() {
            return Ok(false);
        }
        // One upload per session, before the ops borrow the state: the fill
        // asset is adapter-owned (a 1×1 white PNG built here, not game data).
        let fill_asset = if self.ops.iter().any(|op| matches!(op, Op::Fill(_))) {
            Some(self.ensure_fill_asset(host, client)?)
        } else {
            None
        };
        let mut next = BTreeMap::new();
        let mut occurrences: BTreeMap<(String, &'static str), u32> = BTreeMap::new();
        let mut faces: BTreeMap<String, String> = BTreeMap::new();
        for (order, op) in self.ops.iter().enumerate() {
            let (kind, name) = op.named();
            let occurrence = occurrences.entry((name.clone(), kind)).or_insert(0);
            let id = stable_id(kind, &name, *occurrence);
            *occurrence += 1;
            let visual = match op {
                Op::Text(run) => {
                    let face = match faces.get(&run.font) {
                        Some(face) => face.clone(),
                        None => {
                            let face = resolve_text_face(host, client, &run.font)?;
                            faces.insert(run.font.clone(), face.clone());
                            face
                        }
                    };
                    let mut run = run.clone();
                    run.font = face;
                    Visual::Text(run)
                }
                Op::Sprite(sprite) => Visual::Sprite(sprite.clone()),
                Op::Fill(fill) => Visual::Sprite(Sprite {
                    asset: fill_asset
                        .clone()
                        .expect("a fill op resolved its asset before the walk"),
                    bounds: fill.bounds,
                    tint: fill.color,
                }),
            };
            next.insert(id, VisualNode {
                z: order as i32,
                visual,
            });
        }
        let mut commands = Vec::new();
        for (id, node) in &next {
            if self.committed.get(id) != Some(node) {
                commands.push(Command::PutVisual {
                    id: *id,
                    node: node.clone(),
                });
            }
        }
        for id in self.committed.keys() {
            if !next.contains_key(id) {
                commands.push(Command::RemoveVisual { id: *id });
            }
        }
        let changed = !commands.is_empty();
        if changed {
            host.submit(client, &commands)?;
            self.commits = self.commits.saturating_add(1);
        }
        self.committed = next;
        Ok(changed)
    }

    /// Upload the fill asset once and answer its path for every later frame.
    ///
    /// The asset is the port's own 1×1 opaque white PNG ([`FILL_PNG`]), not a
    /// game resource: `Visual::Sprite` stretches it over the target rect and
    /// the sprite `tint` multiplies the white texel into the call's colour, so
    /// a solid `fill`/`fillRange` needs no new scene variant or renderer. The
    /// decoder answers the size and opacity, and a constant that is not the
    /// claimed 1×1 opaque white fails by name here instead of tinting a
    /// different texel than the mechanism assumes.
    fn ensure_fill_asset(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<VfsPath> {
        if let Some(path) = &self.fill_asset {
            return Ok(path.clone());
        }
        let uploaded = host
            .upload_encoded_image(client, FILL_IMAGE_ID, FILL_IMAGE_NAME, &FILL_PNG)
            .context("srpgstudio draw: the fill asset upload")?;
        ensure!(
            uploaded.size == [1, 1] && uploaded.opaque,
            "srpgstudio draw: the fill asset decoded as {}x{} opaque={}, not the 1x1 opaque \
             white texel the tint mechanism assumes",
            uploaded.size[0],
            uploaded.size[1],
            uploaded.opaque
        );
        self.fill_asset = Some(uploaded.path.clone());
        Ok(uploaded.path)
    }

    /// The event layer's message line: one `MessageShow` text in the game
    /// area's bottom band.
    ///
    /// The native view places its window from `root.getDefaultMessageLayout`
    /// (`0x4275E0`, the project message-layout list at `+0x6CC`) and takes its
    /// face, size and colour from the layout's text-UI record; the port decodes
    /// neither (`SATD-srpgstudio-project-fields`, `SATD-srpgstudio-project-ui`).
    /// It therefore draws the record's own text in the bottom band with the
    /// documented default the `TextUI.getFont` answer already uses
    /// (`srpg-default`, 16 px, resolved through the host font library at
    /// commit), white, wrapped by the shared simple layout. Only the placement
    /// is a placeholder; the text is verbatim, which is the value a translation
    /// face binds to.
    pub fn draw_message_text(&mut self, text: &str) -> Result<()> {
        let size: u16 = 16;
        let height = u32::from(size) * 4;
        let bounds = Rect {
            x: 0,
            y: self.screen[1].saturating_sub(height) as i32,
            width: self.screen[0],
            height,
        };
        let run = TextRun {
            text: text.to_string(),
            font: "srpg-default".to_string(),
            size_px: size,
            bounds,
            color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        };
        self.push(Op::Text(run))
    }
}

/// Slot id of the fill asset in the host's generated-image namespace.
///
/// The host mints the path from this id, the size and the content hash, so an
/// identical upload of the same slot resolves to the same logical path.
const FILL_IMAGE_ID: u32 = 0x5346_4C00;
/// Logical name of the fill asset; the suffix selects the shared PNG decoder.
const FILL_IMAGE_NAME: &str = "srpgstudio-fill.png";

/// The port's fill texel: one opaque white 8-bit RGBA pixel.
///
/// A `Visual::Sprite` samples the whole texture across its bounds, so this
/// single texel stretched over a range carries no structure and the tint
/// decides every visible value. 8-bit grey (colour type 0) and RGB/RGBA
/// (types 2 and 6) are all the shared decoder accepts; RGBA makes the
/// intended "white, opaque" explicit in the bytes themselves.
const FILL_PNG: [u8; 68] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0x0F, 0x04, 0x00,
    0x09, 0xFB, 0x03, 0xFD, 0xFB, 0x5E, 0x6B, 0x2B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

/// Resolve one drawn face against the host font library, the same rule Aoi
/// applies to its message face (`resolve_message_face` in
/// `crysirror-aoi/src/native.rs`).
///
/// The host publishes its own face aliases (the Android host has the system
/// CJK face `default`), not the engine's names, so an unbound name — the
/// `textUI.getFont` default `srpg-default` among them — draws with the host
/// `default` face after a logged substitution. Only the face changes: the
/// target bounds, size and shared layout profile stay the caller's, so every
/// advance still comes from the shared layout. A host without a font library
/// fails by name instead of inventing a face.
fn resolve_text_face(
    host: &mut dyn HostServices,
    client: ClientId,
    requested: &str,
) -> Result<String> {
    let library = host.font_library(client)?;
    if let Some(alias) = library.resolve_alias(requested)? {
        return Ok(alias);
    }
    host.append_log(
        client,
        &format!(
            "srpgstudio face {requested} has no published alias; text draws with the host \
             default face"
        ),
    )?;
    Ok("default".to_string())
}

impl Op {
    /// Whether the operation's bounds lie inside a `width` x `height` cache.
    fn bounds_fits(&self, width: i32, height: i32) -> bool {
        let rect = match self {
            Op::Text(run) => run.bounds,
            Op::Sprite(sprite) => sprite.bounds,
            Op::Fill(fill) => fill.bounds,
        };
        rect.x >= 0
            && rect.y >= 0
            && i64::from(rect.x) + i64::from(rect.width) <= i64::from(width)
            && i64::from(rect.y) + i64::from(rect.height) <= i64::from(height)
    }
}

/// FNV-1a over `(kind, name, occurrence)`: a stable id for equal frames.
fn stable_id(kind: &str, name: &str, occurrence: u32) -> u32 {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in kind.bytes().chain([0]).chain(name.bytes()).chain([0]) {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    for byte in occurrence.to_le_bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

thread_local! {
    /// The draw state lent for the script call on this thread.
    static DRAW: RefCell<Option<Rc<RefCell<DrawState>>>> = const { RefCell::new(None) };
}

/// Lends one draw state to the evaluator until dropped; restores the previous.
pub struct DrawScope {
    previous: Option<Rc<RefCell<DrawState>>>,
}

/// Lend `state` for the following script calls on this thread.
pub fn lend(state: Rc<RefCell<DrawState>>) -> DrawScope {
    let previous = DRAW.with(|slot| slot.replace(Some(state)));
    DrawScope { previous }
}

impl Drop for DrawScope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        DRAW.with(|slot| *slot.borrow_mut() = previous);
    }
}

fn with_state<R>(f: impl FnOnce(&mut DrawState) -> Result<R>) -> Result<R> {
    let Some(state) = DRAW.with(|slot| slot.borrow().clone()) else {
        bail!("srpgstudio draw: a drawing call ran with no draw state lent");
    };
    f(&mut state.borrow_mut())
}

fn named(message: impl Into<String>) -> JsValue {
    JsValue::from(JsString::from(message.into()))
}

fn throw(message: impl Into<String>) -> JsError {
    JsNativeError::error().with_message(message.into()).into()
}

fn number_arg(
    args: &[JsValue],
    index: usize,
    method: &str,
    ctx: &mut Context,
) -> JsResult<f64> {
    let value = args.get(index).cloned().unwrap_or_default();
    match value.to_number(ctx) {
        Ok(number) if number.is_finite() => Ok(number),
        _ => Err(throw(format!(
            "srpgstudio draw: {method} argument {} is not a finite number",
            index + 1
        ))),
    }
}

fn int_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<i32> {
    Ok(number_arg(args, index, method, ctx)? as i32)
}

fn text_arg(
    args: &[JsValue],
    index: usize,
    method: &str,
    ctx: &mut Context,
) -> JsResult<String> {
    let value = args.get(index).cloned().unwrap_or_default();
    value
        .to_string(ctx)
        .map(|text| text.to_std_string_escaped())
        .map_err(|_| throw(format!("srpgstudio draw: {method} argument {} is not a string", index + 1)))
}

/// The font argument: an object with the name and pixel size the TextUI record
/// carries. A bare value has no size, and a zero size cannot be a `Visual::Text`.
fn font_arg(
    args: &[JsValue],
    index: usize,
    method: &str,
    ctx: &mut Context,
) -> JsResult<(String, u16)> {
    let value = args.get(index).cloned().unwrap_or_default();
    let Some(object) = value.as_object() else {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a font object at argument {} (a TextUI record's \
             font), got a non-object",
            index + 1
        )));
    };
    let name = object
        .get(JsString::from("name"), ctx)
        .and_then(|name| name.to_string(ctx))
        .map(|name| name.to_std_string_escaped())
        .map_err(|_| throw(format!("srpgstudio draw: {method} font has no readable name")))?;
    let size = object
        .get(JsString::from("size"), ctx)
        .ok()
        .and_then(|size| size.to_number(ctx).ok())
        .unwrap_or(0.0);
    if name.is_empty() || !(1.0..=512.0).contains(&size) {
        return Err(throw(format!(
            "srpgstudio draw: {method} font must carry a name and a size in 1..=512, got \
             {name:?} / {size}"
        )));
    }
    Ok((name, size as u16))
}

fn color_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<Color> {
    let value = int_arg(args, index, method, ctx)? as u32;
    let alpha = if args.len() > index + 1 {
        int_arg(args, index + 1, method, ctx)?.clamp(0, 255) as u8
    } else {
        255
    };
    Ok(Color([
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
        alpha,
    ]))
}

/// One text run; `width`/`height` are the target range.
fn text_run(
    text: String,
    bounds: Rect,
    color: Color,
    font: (String, u16),
    layout: &str,
) -> JsResult<TextRun> {
    if bounds.width == 0 || bounds.height == 0 {
        return Err(throw(
            "srpgstudio draw: a text range with a zero extent has no Visual shape",
        ));
    }
    Ok(TextRun {
        text,
        font: font.0,
        size_px: font.1,
        bounds,
        color,
        layout_profile: layout.to_string(),
    })
}

/// Build the `root.getGraphicsManager()` object.
///
/// Only the members the title path reaches are established; each one writes the
/// per-frame draw list. The members with no shared shape fail by name.
pub fn graphics_manager(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 8] = [
        ("drawText", NativeFunction::from_copy_closure(draw_text)),
        ("drawCharText", NativeFunction::from_copy_closure(draw_char_text)),
        ("drawTextRange", NativeFunction::from_copy_closure(draw_text_range)),
        ("fill", NativeFunction::from_copy_closure(fill)),
        ("fillRange", NativeFunction::from_copy_closure(fill_range)),
        (
            "createCacheGraphics",
            NativeFunction::from_copy_closure(create_cache_graphics),
        ),
        ("setRenderCache", NativeFunction::from_copy_closure(set_render_cache)),
        (
            "resetRenderCache",
            NativeFunction::from_copy_closure(reset_render_cache),
        ),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: GraphicsManager.{name}: {error}"))?;
    }
    Ok(object.into())
}

thread_local! {
    /// The requested full-screen fade `(alpha, range)`.
    ///
    /// `setAlpha`/`setRange` are the only observed calls; the fade itself has
    /// no `Visual` variant (ADR 0105) and `drawAsyncEventData` does not reach
    /// the port, so the request is stored and nothing is drawn.
    static SCREEN_EFFECT: RefCell<(f64, f64, f64)> = const { RefCell::new((1.0, 0.0, 0.0)) };
}

/// `root.getScreenEffect()`: the state object of the screen fade.
pub fn screen_effect(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 4] = [
        ("setAlpha", NativeFunction::from_copy_closure(screen_set_alpha)),
        ("setRange", NativeFunction::from_copy_closure(screen_set_range)),
        ("getAlpha", NativeFunction::from_copy_closure(screen_get_alpha)),
        ("setColor", NativeFunction::from_copy_closure(screen_set_color)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: ScreenEffect.{name}: {error}"))?;
    }
    Ok(object.into())
}

fn screen_set_alpha(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let alpha = number_arg(args, 0, "ScreenEffect.setAlpha", ctx)?;
    SCREEN_EFFECT.with(|slot| slot.borrow_mut().0 = alpha);
    Ok(JsValue::undefined())
}

fn screen_set_range(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let range = number_arg(args, 0, "ScreenEffect.setRange", ctx)?;
    SCREEN_EFFECT.with(|slot| slot.borrow_mut().1 = range);
    Ok(JsValue::undefined())
}

/// `SceneManager.isScreenFilled` compares the answer with 255.
fn screen_get_alpha(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(SCREEN_EFFECT.with(|slot| slot.borrow().0)))
}

/// `SystemTransition.initialize` requests the fade colour (`0x4265xx`).
fn screen_set_color(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let color = number_arg(args, 0, "ScreenEffect.setColor", ctx)?;
    SCREEN_EFFECT.with(|slot| slot.borrow_mut().2 = color);
    Ok(JsValue::undefined())
}

/// `drawText(x, y, text, length, color, alpha, font)`.
fn draw_text(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawText";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let text = text_arg(args, 2, method, ctx)?;
    let length = int_arg(args, 3, method, ctx)?;
    let color = color_arg(args, 4, method, ctx)?;
    let (font_name, size) = font_arg(args, 6, method, ctx)?;
    let chars = text.chars().count() as i32;
    let count = if (0..chars).contains(&length) { length } else { chars };
    let width = (count * i32::from(size)).max(1) as u32;
    let run = text_run(
        text,
        Rect {
            x,
            y,
            width,
            height: u32::from(size),
        },
        color,
        (font_name, size),
        UNWRAPPED_TEXT_LAYOUT,
    )?;
    with_state(|state| state.push(Op::Text(run)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `drawCharText(x, y, text, count, color, alpha, font)`.
fn draw_char_text(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawCharText";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let text = text_arg(args, 2, method, ctx)?;
    let count = int_arg(args, 3, method, ctx)?;
    let color = color_arg(args, 4, method, ctx)?;
    let (font_name, size) = font_arg(args, 6, method, ctx)?;
    let chars: String = text.chars().take(count.max(0) as usize).collect();
    let width = (chars.chars().count() as i32 * i32::from(size)).max(1) as u32;
    let run = text_run(
        chars,
        Rect {
            x,
            y,
            width,
            height: u32::from(size),
        },
        color,
        (font_name, size),
        UNWRAPPED_TEXT_LAYOUT,
    )?;
    with_state(|state| state.push(Op::Text(run)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `drawTextRange(x, y, width, height, format, text, length, color, alpha, font)`.
fn draw_text_range(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.drawTextRange";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    let _format = int_arg(args, 4, method, ctx)?;
    let text = text_arg(args, 5, method, ctx)?;
    let color = color_arg(args, 7, method, ctx)?;
    let (font_name, size) = font_arg(args, 9, method, ctx)?;
    let run = text_run(
        text,
        Rect {
            x,
            y,
            width: u32::try_from(width)
                .map_err(|_| throw(format!("srpgstudio draw: {method} width {width} is negative")))?,
            height: u32::try_from(height).map_err(|_| {
                throw(format!("srpgstudio draw: {method} height {height} is negative"))
            })?,
        },
        color,
        (font_name, size),
        SIMPLE_TEXT_LAYOUT,
    )?;
    with_state(|state| state.push(Op::Text(run)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `fill(color)`: the whole game area in `color` at full alpha.
///
/// The observed call sites are the map layer's no-map background
/// (`singleton-currentmap.js`: `fill(0x0)`) and the title's flow-entry windows;
/// the covered extent is the game area `Config::screen` declares, the same value
/// `root.getGameAreaWidth`/`getGameAreaHeight` answer. Like every manager call
/// the operation lands on the current render target, so a target smaller than
/// the game area fails through the cache clip rule instead of spilling.
fn fill(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.fill";
    let color = color_arg(args, 0, method, ctx)?;
    with_state(|state| {
        let bounds = Rect {
            x: 0,
            y: 0,
            width: state.screen[0],
            height: state.screen[1],
        };
        state.push(Op::Fill(Fill { bounds, color }))
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `fillRange(x, y, width, height, color, alpha)`: one solid range.
///
/// The shape is the retail call surface (`utility-object.js`'s transition
/// `fillRange(0, 0, root.getGameAreaWidth(), root.getGameAreaHeight(), color,
/// alpha)`, `utility-panel.js`'s map-chip fade, and the battle map cache's
/// full-area shade). A zero extent has no `Visual` shape and fails by name,
/// the same rule the text ranges apply.
fn fill_range(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.fillRange";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    let color = color_arg(args, 4, method, ctx)?;
    let bounds = Rect {
        x,
        y,
        width: u32::try_from(width)
            .map_err(|_| throw(format!("srpgstudio draw: {method} width {width} is negative")))?,
        height: u32::try_from(height)
            .map_err(|_| throw(format!("srpgstudio draw: {method} height {height} is negative")))?,
    };
    if bounds.width == 0 || bounds.height == 0 {
        return Err(throw(
            "srpgstudio draw: a fill range with a zero extent has no Visual shape",
        ));
    }
    with_state(|state| state.push(Op::Fill(Fill { bounds, color })))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `createCacheGraphics(width, height)`.
fn create_cache_graphics(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "GraphicsManager.createCacheGraphics";
    let width = int_arg(args, 0, method, ctx)?;
    let height = int_arg(args, 1, method, ctx)?;
    if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive size up to 8192, got {width}x{height}"
        )));
    }
    let id = with_state(|state| {
        let id = state.next_cache;
        state.next_cache += 1;
        state.caches.insert(
            id,
            Cache {
                width,
                height,
                ops: Vec::new(),
            },
        );
        Ok(id)
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    cache_object(ctx, id)
}

/// `setRenderCache(cache)`.
fn set_render_cache(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "GraphicsManager.setRenderCache";
    let id = cache_arg(args, 0, method, ctx)?;
    with_state(|state| {
        if !state.caches.contains_key(&id) {
            bail!("the cache {id} is not open");
        }
        state.target.push(id);
        Ok(())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `resetRenderCache()`.
fn reset_render_cache(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    with_state(|state| {
        state.target.clear();
        Ok(())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// The cache id a cache object carries under `__cache`.
fn cache_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<u32> {
    let value = args.get(index).cloned().unwrap_or_default();
    let Some(object) = value.as_object() else {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a cache graphics object at argument {}, got a \
             non-object",
            index + 1
        )));
    };
    let id = object
        .get(JsString::from("__cache"), ctx)
        .ok()
        .and_then(|value| value.to_number(ctx).ok())
        .unwrap_or(-1.0);
    if !(0.0..=u32::MAX as f64).contains(&id) {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a cache graphics object at argument {}, got an \
             object without a cache id",
            index + 1
        )));
    }
    Ok(id as u32)
}

/// Build one cache graphics object for cache `id`.
pub fn cache_object(ctx: &mut Context, id: u32) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 6] = [
        ("draw", NativeFunction::from_copy_closure(cache_draw)),
        (
            "drawStretchParts",
            NativeFunction::from_copy_closure(cache_draw_stretch_parts),
        ),
        (
            "isCacheAvailable",
            NativeFunction::from_copy_closure(cache_is_available),
        ),
        ("setColor", NativeFunction::from_copy_closure(cache_set_color)),
        ("drawParts", NativeFunction::from_copy_closure(cache_draw_parts)),
        (
            "getName",
            NativeFunction::from_copy_closure(cache_name),
        ),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| throw(format!("srpgstudio draw: cache graphics .{name}: {error}")))?;
    }
    object
        .define_property_or_throw(
            JsString::from("__cache"),
            boa_engine::property::PropertyDescriptor::builder()
                .value(JsValue::from(f64::from(id)))
                .writable(false)
                .enumerable(false)
                .configurable(false),
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: cache graphics id: {error}")))?;
    Ok(object.into())
}

/// `cache.draw(x, y)`.
fn cache_draw(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "cache.draw";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let id = receiver_cache(this, ctx)?;
    let ops = with_state(|state| {
        let Some(cache) = state.caches.get(&id) else {
            bail!("the cache {id} is not open");
        };
        Ok(cache.ops.clone())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    with_state(|state| {
        for op in ops {
            let shifted = match op {
                Op::Text(mut run) => {
                    run.bounds.x += x;
                    run.bounds.y += y;
                    Op::Text(run)
                }
                Op::Sprite(mut sprite) => {
                    sprite.bounds.x += x;
                    sprite.bounds.y += y;
                    Op::Sprite(sprite)
                }
                Op::Fill(mut fill) => {
                    fill.bounds.x += x;
                    fill.bounds.y += y;
                    Op::Fill(fill)
                }
            };
            state.push(shifted)?;
        }
        Ok(())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `cache.drawStretchParts(x, y, width, height, sx, sy, sw, sh)`.
fn cache_draw_stretch_parts(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let method = "cache.drawStretchParts";
    let x = int_arg(args, 0, method, ctx)?;
    let y = int_arg(args, 1, method, ctx)?;
    let width = int_arg(args, 2, method, ctx)?;
    let height = int_arg(args, 3, method, ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(format!(
            "srpgstudio draw: {method} takes a positive target size, got {width}x{height}"
        )));
    }
    let _source = (
        int_arg(args, 4, method, ctx)?,
        int_arg(args, 5, method, ctx)?,
        int_arg(args, 6, method, ctx)?,
        int_arg(args, 7, method, ctx)?,
    );
    let id = receiver_cache(_this, ctx)?;
    let ops = with_state(|state| {
        let Some(cache) = state.caches.get(&id) else {
            bail!("the cache {id} is not open");
        };
        Ok(cache.ops.clone())
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    with_state(|state| {
        match ops.as_slice() {
            [Op::Sprite(sprite)] => {
                let stretched = Sprite {
                    asset: sprite.asset.clone(),
                    bounds: Rect {
                        x,
                        y,
                        width: width as u32,
                        height: height as u32,
                    },
                    tint: sprite.tint,
                };
                state.push(Op::Sprite(stretched))
            }
            ops if ops.iter().all(|op| matches!(op, Op::Text(_))) => {
                for op in ops {
                    if let Op::Text(run) = op {
                        let mut shifted = run.clone();
                        shifted.bounds.x += x;
                        shifted.bounds.y += y;
                        state.push(Op::Text(shifted))?;
                    }
                }
                Ok(())
            }
            _ => bail!(
                "srpgstudio draw: {method} over a cache with mixed picture and text content \
                 has no established visual shape"
            ),
        }
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// The cache id of the current receiver.
///
/// Boa's native functions receive the receiver as `this`; a cache method is
/// always called as `cache.method(...)`, so `this` carries the id. The value is
/// stored under `__cache` when the cache object is built.
fn receiver_cache(this: &JsValue, ctx: &mut Context) -> JsResult<u32> {
    receiver_cache_value(this, ctx)
}

/// `cache.isCacheAvailable()`.
fn cache_is_available(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let id = receiver_cache_value(_this, _ctx)?;
    let available = with_state(|state| {
        Ok(state
            .caches
            .get(&id)
            .map(|cache| !cache.ops.is_empty())
            .unwrap_or(false))
    })
    .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::from(available))
}

/// The cache id from the receiver object.
fn receiver_cache_value(this: &JsValue, ctx: &mut Context) -> JsResult<u32> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a cache method was invoked without a cache receiver",
        ));
    };
    let id = object
        .get(JsString::from("__cache"), ctx)
        .ok()
        .and_then(|value| value.to_number(ctx).ok())
        .unwrap_or(-1.0);
    if !(0.0..=u32::MAX as f64).contains(&id) {
        return Err(throw(
            "srpgstudio draw: a cache method was invoked without a cache receiver",
        ));
    }
    Ok(id as u32)
}

/// `cache.setColor(...)`: pixel effect, not read.
fn cache_set_color(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Err(throw(
        "srpgstudio draw: cache graphics setColor is a pixel effect whose semantics are not read",
    ))
}

/// `cache.drawParts(...)`: atlas slicing is not read.
fn cache_draw_parts(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Err(throw(
        "srpgstudio draw: cache graphics drawParts slices an atlas whose pixel semantics are \
         not read",
    ))
}

/// `cache.getName()`.
fn cache_name(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(named("cache"))
}

/// Build a `Picture` object for a picture the port can name and measure.
///
/// A picture's `draw` and `drawStretchParts` append sprite operations; a picture
/// without a resource path cannot be one, so the caller must construct it only
/// from an established record (stage C's UI table).
pub fn picture_object(
    ctx: &mut Context,
    asset: VfsPath,
    width: u32,
    height: u32,
    name: String,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let asset_text = asset.relative().to_string();
    let methods: [(&str, NativeFunction); 6] = [
        ("draw", NativeFunction::from_copy_closure(picture_draw)),
        (
            "drawStretch",
            NativeFunction::from_copy_closure(picture_draw_stretch),
        ),
        ("getName", NativeFunction::from_copy_closure(picture_name)),
        ("getWidth", NativeFunction::from_copy_closure(picture_width)),
        ("getHeight", NativeFunction::from_copy_closure(picture_height)),
        ("setAlpha", NativeFunction::from_copy_closure(picture_set_alpha)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{name}: {error}"))?;
    }
    for (key, value) in [
        ("__asset", JsValue::from(JsString::from(asset_text))),
        ("__width", JsValue::from(f64::from(width))),
        ("__height", JsValue::from(f64::from(height))),
        ("__name", JsValue::from(JsString::from(name))),
    ] {
        object
            .define_property_or_throw(
                JsString::from(key),
                boa_engine::property::PropertyDescriptor::builder()
                    .value(value)
                    .writable(false)
                    .enumerable(false)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{key}: {error}"))?;
    }
    Ok(object.into())
}

fn picture_field(this: &JsValue, key: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a Picture method was invoked without its receiver",
        ));
    };
    object
        .get(JsString::from(key), ctx)
        .map_err(|_| throw("srpgstudio draw: a Picture method lost its record"))
}

fn picture_asset(this: &JsValue, ctx: &mut Context) -> JsResult<VfsPath> {
    let value = picture_field(this, "__asset", ctx)?;
    let text = value
        .to_string(ctx)
        .map(|text| text.to_std_string_escaped())
        .map_err(|_| throw("srpgstudio draw: a Picture has no readable asset"))?;
    VfsPath::new(Mount::Asset, &text)
        .map_err(|error| throw(format!("srpgstudio draw: Picture asset: {error}")))
}

fn picture_draw(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let x = int_arg(args, 0, "Picture.draw", ctx)?;
    let y = int_arg(args, 1, "Picture.draw", ctx)?;
    let asset = picture_asset(this, ctx)?;
    let width = picture_field(this, "__width", ctx)?.to_number(ctx).unwrap_or(0.0);
    let height = picture_field(this, "__height", ctx)?.to_number(ctx).unwrap_or(0.0);
    if width < 1.0 || height < 1.0 {
        return Err(throw(
            "srpgstudio draw: a Picture without a positive size has no Visual shape",
        ));
    }
    let sprite = Sprite {
        asset,
        bounds: Rect {
            x,
            y,
            width: width as u32,
            height: height as u32,
        },
        tint: Color([255; 4]),
    };
    with_state(|state| state.push(Op::Sprite(sprite)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

fn picture_draw_stretch(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let x = int_arg(args, 0, "Picture.drawStretch", ctx)?;
    let y = int_arg(args, 1, "Picture.drawStretch", ctx)?;
    let width = int_arg(args, 2, "Picture.drawStretch", ctx)?;
    let height = int_arg(args, 3, "Picture.drawStretch", ctx)?;
    if width <= 0 || height <= 0 {
        return Err(throw(
            "srpgstudio draw: Picture.drawStretch takes a positive target size",
        ));
    }
    let asset = picture_asset(this, ctx)?;
    let sprite = Sprite {
        asset,
        bounds: Rect {
            x,
            y,
            width: width as u32,
            height: height as u32,
        },
        tint: Color([255; 4]),
    };
    with_state(|state| state.push(Op::Sprite(sprite)))
        .map_err(|error| throw(format!("srpgstudio draw: {error:#}")))?;
    Ok(JsValue::undefined())
}

fn picture_name(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_field(this, "__name", ctx)
}

fn picture_width(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_field(this, "__width", ctx)
}

fn picture_height(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    picture_field(this, "__height", ctx)
}

fn picture_set_alpha(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Err(throw(
        "srpgstudio draw: Picture.setAlpha is a pixel effect whose semantics are not read",
    ))
}

/// Build the `root.queryTextUI(key)` object from one decoded record.
///
/// The native object is the interface at record `+0x2C`, declared by the type
/// library as `IScriptInteropTextUI` with `getFont`, `getColor` and
/// `getUIImage`. `getColor` answers the colour the record load (`0x4816C0`)
/// byte-swapped into `+0x18`; the `getFont` and `getUIImage` handlers are not
/// read, and their record fields (`+0x14`, `+0x20`, `+0x24`) carry no
/// established meaning, so both fail by name instead of answering a guess
/// (`SATD-srpgstudio-project-ui`).
pub fn text_ui_object(
    record: &crate::project::TextUiRecord,
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 3] = [
        ("getColor", NativeFunction::from_copy_closure(text_ui_color)),
        ("getFont", NativeFunction::from_copy_closure(text_ui_font)),
        ("getUIImage", NativeFunction::from_copy_closure(text_ui_image)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: TextUI.{name}: {error}"))?;
    }
    object
        .define_property_or_throw(
            JsString::from("__color"),
            boa_engine::property::PropertyDescriptor::builder()
                .value(JsValue::from(f64::from(record.color_rgb())))
                .writable(false)
                .enumerable(false)
                .configurable(false),
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio draw: TextUI colour: {error}"))?;
    Ok(object.into())
}

fn text_ui_field(this: &JsValue, key: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a TextUI method was invoked without its receiver",
        ));
    };
    object
        .get(JsString::from(key), ctx)
        .map_err(|_| throw("srpgstudio draw: a TextUI method lost its record"))
}

/// `textui.getColor()`: the loader-swapped record colour.
fn text_ui_color(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    text_ui_field(this, "__color", ctx)
}

/// `textui.getFont()`: the project font record is unread, so the port answers a
/// documented default font object instead of a decoded one.
///
/// The native handler is the interface at TextUI record `+0x2C`
/// (`IScriptInteropTextUI.getFont`); its record field (`+0x14`) and the project
/// font list are unread. The frame only needs a font with a face and a pixel
/// size to build a `Visual::Text`, so the port uses the engine's default text
/// size (16 px) and a fixed face label; the gap is registered under
/// `SATD-srpgstudio-project-ui`. The label is not a host face: the draw commit
/// resolves it through the host font library and draws with the host `default`
/// after a logged substitution when it is unpublished (`resolve_text_face`).
fn text_ui_font(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    object
        .set(
            JsString::from("name"),
            JsValue::from(JsString::from("srpg-default")),
            false,
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: TextUI.getFont: {error}")))?;
    object
        .set(
            JsString::from("size"),
            JsValue::from(16.0),
            false,
            ctx,
        )
        .map_err(|error| throw(format!("srpgstudio draw: TextUI.getFont: {error}")))?;
    Ok(object.into())
}

/// `textui.getUIImage()`: the record's image reference is not established.
///
/// The type library declares `getUIImage([RetVal] image As Object*)`; the
/// record load stores two words at `+0x20`/`+0x24` whose meaning (graphics
/// group, selector/index) and handler are unread, and the project graphics
/// lists are not decoded. The port answers null — the value the scripts already
/// test against — rather than inventing a picture object; the gap is registered
/// under `SATD-srpgstudio-project-ui`.
fn text_ui_image(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

/// Build the picture `root.queryUI` answers for one resolved graphics record.
///
/// The native picture wrapper (`0x423CB0`: object `0x463400`, width/height
/// from the loaded image's `vtable+0x34`/`+0x38`) draws the picture the
/// graphics record names: `0x430CF0` looks the record name up in the
/// `runtime.rts` set-A name lists (`[0x5030B0 + category*4]`, the pool's
/// sixteen slots) and loads the division the matching pool record carries.
/// The port decodes that mapping — category and name — but does not measure or
/// decode the pool division, so `getName` answers the record's name while the
/// measure and draw members fail by name (`SATD-srpgstudio-project-graphics`).
pub fn graphics_picture(
    ctx: &mut Context,
    record: &crate::project::GraphicsRecord,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, NativeFunction); 5] = [
        ("getName", NativeFunction::from_copy_closure(graphics_picture_name)),
        ("getWidth", NativeFunction::from_copy_closure(graphics_picture_measure)),
        ("getHeight", NativeFunction::from_copy_closure(graphics_picture_measure)),
        ("draw", NativeFunction::from_copy_closure(graphics_picture_draw)),
        ("drawStretch", NativeFunction::from_copy_closure(graphics_picture_draw)),
    ];
    for (name, function) in methods {
        object
            .set(
                JsString::from(name),
                FunctionObjectBuilder::new(ctx.realm(), function)
                    .name(JsString::from(name))
                    .length(0)
                    .build(),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{name}: {error}"))?;
    }
    for (key, value) in [
        ("__name", JsValue::from(JsString::from(record.name.clone()))),
        (
            "__pool",
            JsValue::from(JsString::from(format!(
                "runtime.rts/A[{}].{}",
                record.category,
                record.kind_label()
            ))),
        ),
    ] {
        object
            .define_property_or_throw(
                JsString::from(key),
                boa_engine::property::PropertyDescriptor::builder()
                    .value(value)
                    .writable(false)
                    .enumerable(false)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio draw: Picture.{key}: {error}"))?;
    }
    Ok(object.into())
}

fn graphics_picture_field(this: &JsValue, key: &str, ctx: &mut Context) -> JsResult<String> {
    let Some(object) = this.as_object() else {
        return Err(throw(
            "srpgstudio draw: a Picture method was invoked without its receiver",
        ));
    };
    object
        .get(JsString::from(key), ctx)
        .map_err(|_| throw("srpgstudio draw: a Picture method lost its record"))?
        .to_string(ctx)
        .map(|text| text.to_std_string_escaped())
        .map_err(|_| throw("srpgstudio draw: a Picture has no readable record"))
}

/// `picture.getName()`: the graphics record's name, the pool record key.
fn graphics_picture_name(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    graphics_picture_field(this, "__name", ctx).map(|name| JsValue::from(JsString::from(name)))
}

/// `picture.getWidth()`/`getHeight()`: the pool division is not measured.
fn graphics_picture_measure(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = graphics_picture_field(this, "__name", ctx)?;
    let pool = graphics_picture_field(this, "__pool", ctx)?;
    Err(throw(format!(
        "srpgstudio draw: Picture {name:?} resolves to {pool}, but the runtime pool division is \
         not measured ({})",
        crate::project::SATD_PROJECT_GRAPHICS
    )))
}

/// `picture.draw`/`drawStretch`: the pool division is not decoded.
fn graphics_picture_draw(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = graphics_picture_field(this, "__name", ctx)?;
    let pool = graphics_picture_field(this, "__pool", ctx)?;
    Err(throw(format!(
        "srpgstudio draw: Picture {name:?} resolves to {pool}, but the runtime pool division is \
         not decoded ({})",
        crate::project::SATD_PROJECT_GRAPHICS
    )))
}
