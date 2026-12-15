// SPDX-License-Identifier: MPL-2.0
//! The SRPG Studio picture provider: selector-to-asset resolution and cache.
//!
//! The retail mappings this module implements come from the measured container
//! layout (`docs/native-api/srpgstudio.md`, `docs/rendering-evidence-regression.md`):
//!
//! * a project UI record with graphics selector `0` addresses `data.dts` bulk
//!   group `15 + group`, record `graphics_index`, division `image_selector`;
//! * a project UI record with graphics selector `1` addresses `runtime.rts`
//!   PoolSet C slot `group`, record `graphics_index`, division `image_selector`;
//! * any other selector (`2` for `gamelogo_frame`) keeps the native null branch;
//! * the scene table backgrounds map `titleback`/`gameoverback`/`endingback`
//!   (scene types 0/1/2) to `runtime.rts` PoolSet A slot 11 records 0/1/2.
//!
//! Pictures are decoded once through the shared picture decoder
//! ([`crysiroir_image::decode_standard`]) and cached by their source key, so a
//! frame's draw calls reuse the same decoded surface and encoded payload.
//! The provider is installed per script host (`install_provider`); without an
//! installed provider the resolver answers `None`, which keeps the stock null
//! branches instead of fabricating a picture.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{Read, Seek};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail, ensure};

use crate::archive::sdts::{self, Sdts};
use crate::archive::srts::{self, PoolSet};
use crate::crypto::KeySchedule;
use crate::media::MediaKind;
use crate::project::GraphicsRecord;

/// The project UI table's graphics-list count (`project+0x520`/`+0x55C`:
/// fifteen class-`0x12E` lists per selector).
pub const UI_GRAPHICS_LISTS: u32 = 15;

/// Number of `data.dts` bulk groups before the first UI picture group.
pub const PROJECT_UI_GROUP_BASE: u32 = 15;

/// The runtime pool slot that carries the scene backgrounds.
pub const SCENE_BACKGROUND_SLOT: u8 = 11;

/// The runtime pool set an address refers to.
///
/// Mirrors [`PoolSet`] with `Ord` so it can key the provider cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuntimeSet {
    A,
    B,
    C,
}

impl RuntimeSet {
    fn to_pool_set(self) -> PoolSet {
        match self {
            RuntimeSet::A => PoolSet::A,
            RuntimeSet::B => PoolSet::B,
            RuntimeSet::C => PoolSet::C,
        }
    }

    fn label(self) -> &'static str {
        match self {
            RuntimeSet::A => "A",
            RuntimeSet::B => "B",
            RuntimeSet::C => "C",
        }
    }
}

/// One addressable picture source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PictureSource {
    /// A record of a `runtime.rts` pool slot.
    RuntimePool {
        set: RuntimeSet,
        slot: u8,
        index: u32,
    },
    /// A record of a `data.dts` offset-indexed bulk group.
    ProjectBulk { group: u32, index: u32 },
}

impl PictureSource {
    /// The readable source key used by the cache and the upload names.
    pub fn key(self) -> String {
        match self {
            PictureSource::RuntimePool { set, slot, index } => {
                format!("runtime.rts:{}:{}:{}", set.label(), slot, index)
            }
            PictureSource::ProjectBulk { group, index } => {
                format!("data.dts:{}:{}", group, index)
            }
        }
    }
}

/// One decoded picture: the metadata and pixels the draw layer uploads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPicture {
    /// Source key including the division, e.g. `runtime.rts:A:11:0:0`.
    pub source_key: String,
    /// The record name the container carries.
    pub name: String,
    /// The encoded form (`png` or `jpeg`).
    pub kind: MediaKind,
    /// Decoded width in pixels.
    pub width: u32,
    /// Decoded height in pixels.
    pub height: u32,
    /// The original encoded file bytes.
    pub encoded: Arc<[u8]>,
    /// The decoded straight RGBA pixels, row-major.
    pub rgba: Arc<[u8]>,
}

/// One `data.dts` bulk-group record holding picture divisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPictureRecord {
    /// The record's stored index word (the list id the UI record addresses).
    pub index: u32,
    /// The record name.
    pub name: String,
    /// Encrypted-then-decoded divisions in stored order; empty divisions are
    /// omitted, the way the bulk loader treats a zero-length part.
    pub divisions: Vec<Arc<[u8]>>,
}

/// The runtime pool pictures (`runtime.rts`), parsed lazily per lookup.
#[derive(Debug)]
struct RuntimePictures {
    bytes: Arc<[u8]>,
}

impl RuntimePictures {
    fn new(bytes: Arc<[u8]>) -> Result<Self> {
        srts::parse(&bytes).context("srpgstudio picture: runtime.rts")?;
        Ok(Self { bytes })
    }

    fn resolve(
        &self,
        set: RuntimeSet,
        slot: u8,
        index: u32,
        division: u32,
    ) -> Result<Option<(String, String, &[u8])>> {
        let pool = srts::parse(&self.bytes).context("srpgstudio picture: runtime.rts")?;
        let wanted = set.to_pool_set();
        let Some(entry) = pool
            .pools()
            .iter()
            .find(|entry| entry.set == wanted && entry.slot == slot)
        else {
            return Ok(None);
        };
        let records = &pool.records()[entry.records.start as usize..entry.records.end as usize];
        let Some(record) = records.get(index as usize) else {
            return Ok(None);
        };
        let Some(part) = record.parts.get(division as usize) else {
            bail!(
                "srpgstudio picture: runtime.rts set {:?} slot {slot} record {index} ({:?}) \
                 carries {} division(s); division {division} is outside the record",
                set,
                record.name,
                record.parts.len()
            );
        };
        let bytes = pool.open_resource(part).with_context(|| {
            format!(
                "srpgstudio picture: runtime.rts set {:?} slot {slot} record {index} \
                 division {division}",
                set
            )
        })?;
        Ok(Some((record.name.clone(), set.label().to_string(), bytes)))
    }

    fn find_name(&self, name: &str) -> Result<Option<(RuntimeSet, u8, u32)>> {
        let pool = srts::parse(&self.bytes).context("srpgstudio picture: runtime.rts")?;
        for entry in pool.pools() {
            if entry.set == PoolSet::B {
                continue;
            }
            let set = match entry.set {
                PoolSet::A => RuntimeSet::A,
                PoolSet::B => RuntimeSet::B,
                PoolSet::C => RuntimeSet::C,
            };
            let records = &pool.records()[entry.records.start as usize..entry.records.end as usize];
            if let Some((index, _)) = records
                .iter()
                .enumerate()
                .find(|(_, record)| record.name == name)
            {
                return Ok(Some((set, entry.slot, index as u32)));
            }
        }
        Ok(None)
    }
}

/// The picture provider: the installed runtime pool, project bulk groups and
/// the decode cache.
#[derive(Debug, Default)]
pub struct PictureProvider {
    runtime: Option<RuntimePictures>,
    project_groups: BTreeMap<u32, Vec<ProjectPictureRecord>>,
    cache: RefCell<BTreeMap<String, Arc<ResolvedPicture>>>,
}

impl PictureProvider {
    /// An empty provider: every lookup answers the null branch.
    pub fn new() -> Self {
        Self::default()
    }

    /// Install the `runtime.rts` bytes (read-only; nothing is written back).
    pub fn install_runtime_pool(&mut self, bytes: Arc<[u8]>) -> Result<()> {
        self.runtime = Some(RuntimePictures::new(bytes)?);
        self.cache.borrow_mut().clear();
        Ok(())
    }

    /// Install one decoded `data.dts` bulk group (records in stored order).
    pub fn install_project_group(&mut self, group: u32, records: Vec<ProjectPictureRecord>) {
        self.project_groups.insert(group, records);
        self.cache.borrow_mut().clear();
    }

    /// Resolve one source division, answering `None` when the addressed
    /// record is absent.
    pub fn resolve(
        &self,
        source: PictureSource,
        division: u32,
    ) -> Result<Option<Arc<ResolvedPicture>>> {
        match source {
            PictureSource::RuntimePool { set, slot, index } => {
                let Some(runtime) = &self.runtime else {
                    return Ok(None);
                };
                let Some((name, _, bytes)) = runtime.resolve(set, slot, index, division)? else {
                    return Ok(None);
                };
                let key = format!("{}:{division}", source.key());
                let decoded = decode_picture(&key, &name, bytes)?;
                Ok(Some(self.cached(key, decoded)))
            }
            PictureSource::ProjectBulk { group, index } => {
                let Some(records) = self.project_groups.get(&group) else {
                    return Ok(None);
                };
                let Some(record) = records
                    .iter()
                    .find(|record| record.index == index)
                    .or_else(|| records.get(index as usize))
                else {
                    return Ok(None);
                };
                let Some(bytes) = record.divisions.get(division as usize) else {
                    bail!(
                        "srpgstudio picture: data.dts group {group} record {index} ({:?}) \
                         carries {} division(s); division {division} is outside the record",
                        record.name,
                        record.divisions.len()
                    );
                };
                let key = format!("{}:{division}", source.key());
                let decoded = decode_picture(&key, &record.name, bytes)?;
                Ok(Some(self.cached(key, decoded)))
            }
        }
    }

    fn cached(&self, key: String, decoded: ResolvedPicture) -> Arc<ResolvedPicture> {
        if let Some(hit) = self.cache.borrow().get(&key) {
            return Arc::clone(hit);
        }
        let picture = Arc::new(decoded);
        self.cache
            .borrow_mut()
            .insert(key, Arc::clone(&picture));
        picture
    }

    /// Resolve a decoded graphics record: the record's graphics type and id
    /// name the candidate sources, and the record name confirms the hit. A
    /// name search over the installed sources covers records whose id word is
    /// not a slot ordinal.
    pub fn resolve_record(
        &self,
        record: &GraphicsRecord,
    ) -> Result<Option<Arc<ResolvedPicture>>> {
        if record.category < UI_GRAPHICS_LISTS {
            let candidates = [
                PictureSource::ProjectBulk {
                    group: PROJECT_UI_GROUP_BASE + record.category,
                    index: record.id,
                },
                PictureSource::RuntimePool {
                    set: RuntimeSet::C,
                    slot: record.category as u8,
                    index: record.id,
                },
            ];
            for source in candidates {
                if let Some(picture) = self.resolve(source, 0)?
                    && picture.name == record.name
                {
                    return Ok(Some(picture));
                }
            }
        }
        if let Some((set, slot, index)) = self.runtime.as_ref().and_then(|runtime| {
            runtime.find_name(&record.name).ok().flatten()
        }) {
            if let Some(picture) = self.resolve(
                PictureSource::RuntimePool { set, slot, index },
                0,
            )? {
                return Ok(Some(picture));
            }
        }
        for (group, records) in &self.project_groups {
            if let Some(record_found) = records.iter().find(|item| item.name == record.name) {
                if let Some(picture) = self.resolve(
                    PictureSource::ProjectBulk {
                        group: *group,
                        index: record_found.index,
                    },
                    0,
                )? {
                    return Ok(Some(picture));
                }
            }
        }
        Ok(None)
    }

    /// Resolve one UI record through the selector mapping.
    pub fn resolve_ui(
        &self,
        selector: u32,
        group: u32,
        index: u32,
        division: u32,
    ) -> Result<Option<Arc<ResolvedPicture>>> {
        let Some(source) = ui_picture_source(selector, group, index) else {
            return Ok(None);
        };
        self.resolve(source, division)
    }

    /// Resolve one scene type's background picture through the scene table
    /// mapping (`titleback`/`gameoverback`/`endingback`).
    pub fn resolve_scene(&self, scene_type: i32) -> Result<Option<Arc<ResolvedPicture>>> {
        let Some(source) = scene_background_source(scene_type) else {
            return Ok(None);
        };
        self.resolve(source, 0)
    }
}

/// Decode one picture division through the shared picture decoder.
pub fn decode_picture(
    source_key: &str,
    name: &str,
    bytes: &[u8],
) -> Result<ResolvedPicture> {
    let kind = MediaKind::sniff(bytes).ok_or_else(|| {
        anyhow!("srpgstudio picture: {source_key} ({name}) carries an unrecognised payload")
    })?;
    match kind {
        MediaKind::Png | MediaKind::Jpeg => {}
        other => bail!(
            "srpgstudio picture: {source_key} ({name}) is {}, not a picture",
            other.label()
        ),
    }
    let surface = crysirror_image::decode_standard(bytes)
        .with_context(|| format!("srpgstudio picture: {source_key} ({name}) does not decode"))?;
    ensure!(
        surface.width > 0 && surface.height > 0,
        "srpgstudio picture: {source_key} ({name}) decoded as {}x{}",
        surface.width,
        surface.height
    );
    ensure!(
        surface.rgba.len() == surface.width as usize * surface.height as usize * 4,
        "srpgstudio picture: {source_key} ({name}) decoded surface has {} byte(s), not the \
         {}x{} RGBA extent",
        surface.rgba.len(),
        surface.width,
        surface.height
    );
    Ok(ResolvedPicture {
        source_key: source_key.to_string(),
        name: name.to_string(),
        kind,
        width: surface.width,
        height: surface.height,
        encoded: Arc::from(bytes),
        rgba: Arc::from(surface.rgba),
    })
}

/// Decode one `data.dts` offset-indexed bulk group into picture records.
///
/// Group offsets come from the container header's 35-entry table; every
/// record's parts decrypt through [`sdts::read_group_parts`] with the record
/// schedule and zero-length parts are omitted (the bulk layout stores an empty
/// division for records that carry fewer than four).
pub fn decode_project_group<R: Read + Seek>(
    reader: &mut R,
    header: &Sdts,
    schedule: &KeySchedule,
    group_index: usize,
) -> Result<Vec<ProjectPictureRecord>> {
    let start = *header.groups.get(group_index).with_context(|| {
        format!(
            "srpgstudio picture: the container declares no bulk group {group_index}"
        )
    })?;
    let end = header
        .groups
        .get(group_index + 1)
        .copied()
        .unwrap_or(header.payload_end);
    let group = sdts::read_group(reader, start, end).with_context(|| {
        format!(
            "srpgstudio picture: data.dts bulk group {group_index} at {start:#x}..{end:#x}"
        )
    })?;
    let mut records = Vec::with_capacity(group.records.len());
    for record in &group.records {
        let parts = sdts::read_group_parts(reader, record, Some(schedule)).with_context(|| {
            format!(
                "srpgstudio picture: data.dts group {group_index} record {:?}",
                record.name
            )
        })?;
        let divisions = parts
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(|part| Arc::<[u8]>::from(part))
            .collect();
        records.push(ProjectPictureRecord {
            index: record.index,
            name: record.name.clone(),
            divisions,
        });
    }
    Ok(records)
}

/// The picture source a project UI record addresses, or `None` for the
/// native null selectors.
///
/// `index` mirrors the resolver's signed 16-bit read: bit 15 set is negative
/// and matches no record.
pub fn ui_picture_source(selector: u32, group: u32, index: u32) -> Option<PictureSource> {
    if index > 0x7FFF || group >= UI_GRAPHICS_LISTS {
        return None;
    }
    match selector {
        0 => Some(PictureSource::ProjectBulk {
            group: PROJECT_UI_GROUP_BASE + group,
            index,
        }),
        1 => Some(PictureSource::RuntimePool {
            set: RuntimeSet::C,
            slot: group as u8,
            index,
        }),
        _ => None,
    }
}

/// The scene-table background name for a scene type.
pub fn scene_background_name(scene_type: i32) -> Option<&'static str> {
    match scene_type {
        0 => Some("titleback"),
        1 => Some("gameoverback"),
        2 => Some("endingback"),
        _ => None,
    }
}

/// The picture source a scene type's background addresses.
pub fn scene_background_source(scene_type: i32) -> Option<PictureSource> {
    if scene_background_name(scene_type).is_none() {
        return None;
    }
    Some(PictureSource::RuntimePool {
        set: RuntimeSet::A,
        slot: SCENE_BACKGROUND_SLOT,
        index: scene_type as u32,
    })
}

/// Resolve a UI record through an explicit provider.
pub fn resolve_ui_record(
    selector: u32,
    group: u32,
    index: u32,
    division: u32,
    provider: &PictureProvider,
) -> Result<Option<Arc<ResolvedPicture>>> {
    provider.resolve_ui(selector, group, index, division)
}

thread_local! {
    /// The host's installed picture provider, if any.
    static PROVIDER: RefCell<Option<Rc<PictureProvider>>> = const { RefCell::new(None) };
    /// Resolved pictures handed to JS objects, keyed by a numeric token.
    static PICTURES: RefCell<BTreeMap<u32, Arc<ResolvedPicture>>> =
        const { RefCell::new(BTreeMap::new()) };
    static NEXT_PICTURE: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}

/// Install the picture provider for the following script/draw calls.
pub fn install_provider(provider: Option<Rc<PictureProvider>>) {
    PROVIDER.with(|slot| *slot.borrow_mut() = provider);
}

/// Whether a picture provider is installed.
pub fn provider_installed() -> bool {
    PROVIDER.with(|slot| slot.borrow().is_some())
}

/// The installed provider, when present.
pub fn current_provider() -> Option<Rc<PictureProvider>> {
    PROVIDER.with(|slot| slot.borrow().clone())
}

/// Clear the installed provider and the resolved-picture registry.
pub fn reset_pictures() {
    PROVIDER.with(|slot| *slot.borrow_mut() = None);
    PICTURES.with(|slot| slot.borrow_mut().clear());
    NEXT_PICTURE.with(|slot| slot.set(1));
}

/// Register one resolved picture for a JS object and answer its token.
pub fn register_picture(picture: Arc<ResolvedPicture>) -> u32 {
    let token = NEXT_PICTURE.with(|slot| {
        let token = slot.get();
        slot.set(token.wrapping_add(1));
        token
    });
    PICTURES.with(|slot| {
        slot.borrow_mut().insert(token, picture);
    });
    token
}

/// The resolved picture a JS object token refers to.
pub fn lookup_picture(token: u32) -> Option<Arc<ResolvedPicture>> {
    PICTURES.with(|slot| slot.borrow().get(&token).cloned())
}

/// Resolve a scene background against the installed provider.
pub fn resolve_scene_background(scene_type: i32) -> Result<Option<Arc<ResolvedPicture>>> {
    let Some(provider) = current_provider() else {
        return Ok(None);
    };
    provider.resolve_scene(scene_type)
}

/// Resolve a graphics record against the installed provider.
pub fn resolve_graphics_record(
    record: &GraphicsRecord,
) -> Result<Option<Arc<ResolvedPicture>>> {
    let Some(provider) = current_provider() else {
        return Ok(None);
    };
    provider.resolve_record(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::DrawState;
    use crate::project::GraphicsRecord;
    use boa_engine::object::JsObject;
    use boa_engine::{Context, JsString, JsValue};
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_core::service::{FileSystem, HostServices, LogReceipt, UploadedImage};
    use crysirror_core::state::{ClientId, Command, Visual};
    use crysirror_image::{ImageSurface, encode_png};

    fn new_context() -> Context {
        let context: Context = Default::default();
        context
    }

    struct ProviderGuard;
    impl Drop for ProviderGuard {
        fn drop(&mut self) {
            reset_pictures();
            crate::script_js::reset_session_scalars();
        }
    }

    fn setup_provider() -> ProviderGuard {
        reset_pictures();
        ProviderGuard
    }

    fn png(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            rgba.extend_from_slice(&pixel);
        }
        encode_png(&ImageSurface {
            width,
            height,
            rgba,
        })
        .expect("encode synthetic PNG")
    }

    fn push_name(out: &mut Vec<u8>, name: &str) {
        let units: Vec<u16> = name.encode_utf16().collect();
        out.extend_from_slice(&((units.len() as u32 + 1) * 2).to_le_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }

    fn push_record(out: &mut Vec<u8>, name: &str, id: u32, parts: &[Vec<u8>]) {
        push_name(out, name);
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        for part in parts {
            out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        }
        for part in parts {
            out.extend_from_slice(part);
        }
    }

    /// A minimal SRTS v10 pool carrying the two slots the picture provider reads
    /// plus empty pools elsewhere.
    fn runtime_pool_fixture() -> Vec<u8> {
        let mut bytes = vec![0u8; 0x90];
        bytes[..4].copy_from_slice(b"SRTS");
        bytes[4..8].copy_from_slice(&10u32.to_le_bytes());

        let mut pool_table = |records: &[(String, u32, Vec<Vec<u8>>)]| -> u32 {
            let table = bytes.len() as u32;
            bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
            let mut record_bytes = Vec::new();
            let base = 4 + 4 * records.len() as u32;
            let mut offsets = Vec::new();
            for (name, id, parts) in records {
                offsets.push(base + record_bytes.len() as u32);
                push_record(&mut record_bytes, name, *id, parts);
            }
            for offset in offsets {
                bytes.extend_from_slice(&offset.to_le_bytes());
            }
            bytes.extend_from_slice(&record_bytes);
            table
        };

        // Pool order is the parser's own: A 0..16, B 0..2, C 0..15.
        let a11 = pool_table(&[
            ("风景".to_string(), 0, vec![png(4, 3, [0x10, 0x20, 0x30, 0xFF])]),
            ("游戏终结".to_string(), 1, vec![png(3, 2, [0x40, 0x50, 0x60, 0xFF])]),
            ("片尾".to_string(), 2, vec![png(2, 2, [0x70, 0x80, 0x90, 0xFF])]),
        ]);
        let c10 = pool_table(&[
            ("手型光标".to_string(), 0, vec![png(5, 7, [0xAA, 0xBB, 0xCC, 0xFF])]),
        ]);
        let empty = pool_table(&[]);

        for set in PoolSet::ALL {
            for slot in 0..set.slots() {
                let target = match (set, slot) {
                    (PoolSet::A, 11) => a11,
                    (PoolSet::C, 10) => c10,
                    _ => empty,
                };
                let field = set.header_offset() + 4 * usize::from(slot);
                bytes[field..field + 4].copy_from_slice(&target.to_le_bytes());
            }
        }
        let logical = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&logical.to_le_bytes());
        bytes
    }

    fn provider_fixture() -> PictureProvider {
        let mut provider = PictureProvider::new();
        provider
            .install_runtime_pool(Arc::from(runtime_pool_fixture()))
            .expect("runtime pool fixture");
        provider.install_project_group(
            15,
            vec![ProjectPictureRecord {
                index: 0,
                name: "青ウインドウ改".to_string(),
                divisions: vec![Arc::from(png(6, 8, [0x11, 0x22, 0x33, 0xFF]))],
            }],
        );
        provider
    }

    fn call_method(
        object: &JsObject,
        name: &str,
        args: &[JsValue],
        ctx: &mut Context,
    ) -> Result<JsValue> {
        let method = object
            .get(JsString::from(name), ctx)
            .map_err(|error| anyhow!("{error}"))?;
        let callable = method
            .as_callable()
            .ok_or_else(|| anyhow!("{name} is not a method"))?;
        callable
            .call(&object.clone().into(), args, ctx)
            .map_err(|error| anyhow!("{error}"))
    }

    fn number(value: &JsValue, ctx: &mut Context) -> f64 {
        value.to_number(ctx).unwrap_or(f64::NAN)
    }

    struct PictureHost {
        uploads: Vec<(u32, String, Vec<u8>, VfsPath)>,
        commands: Vec<Command>,
    }

    impl Default for PictureHost {
        fn default() -> Self {
            Self {
                uploads: Vec::new(),
                commands: Vec::new(),
            }
        }
    }

    impl FileSystem for PictureHost {
        fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(crysirror_core::Error::NotFound)
        }
        fn write_atomic(
            &mut self,
            _client: ClientId,
            _path: &VfsPath,
            _data: &[u8],
        ) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
    }

    impl HostServices for PictureHost {
        fn submit(
            &mut self,
            _client: ClientId,
            commands: &[Command],
        ) -> crysirror_core::Result<()> {
            self.commands.extend_from_slice(commands);
            Ok(())
        }
        fn now_ms(&self) -> u64 {
            0
        }
        fn append_log(
            &mut self,
            client: ClientId,
            _message: &str,
        ) -> crysirror_core::Result<LogReceipt> {
            Ok(LogReceipt {
                client,
                sequence: 0,
            })
        }
        fn upload_encoded_image(
            &mut self,
            _client: ClientId,
            id: u32,
            name: &str,
            bytes: &[u8],
        ) -> crysirror_core::Result<UploadedImage> {
            let surface = crate::media::decode_image(
                &crysirror_image::DecoderRegistry::default(),
                bytes,
            )
            .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))?;
            let path = VfsPath::new(
                Mount::Asset,
                &format!("__crysirror/{id}-{}-{}.png", surface.width, surface.height),
            )?;
            let opaque = surface.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
            self.uploads
                .push((id, name.to_string(), bytes.to_vec(), path.clone()));
            Ok(UploadedImage {
                path,
                size: [surface.width, surface.height],
                opaque,
            })
        }
    }

    fn put_visuals(commands: &[Command]) -> Vec<(u32, crysirror_core::state::Sprite)> {
        let mut sprites = Vec::new();
        for command in commands {
            if let Command::PutVisual { id, node } = command {
                if let Visual::Sprite(sprite) = &node.visual {
                    sprites.push((*id, sprite.clone()));
                }
            }
        }
        sprites
    }

    #[test]
    fn srpg_playable_scene_background_picture_from_runtime_pool() -> Result<()> {
        let _guard = setup_provider();
        let provider = Rc::new(provider_fixture());
        install_provider(Some(Rc::clone(&provider)));

        let mut ctx = new_context();
        let controller = crate::script_js::scene_controller(
            0,
            crate::script_js::NewGameStart::default(),
            &mut ctx,
        )?;
        let object = controller
            .as_object()
            .ok_or_else(|| anyhow!("scene controller object"))?;
        let names = ["风景", "游戏终结", "片尾"];
        let sizes = [(4, 3), (3, 2), (2, 2)];
        for (scene_type, (name, (width, height))) in
            names.iter().zip(sizes).enumerate()
        {
            let picture = call_method(
                object,
                "getSceneBackgroundImage",
                &[JsValue::from(scene_type as f64)],
                &mut ctx,
            )?;
            let picture = picture
                .as_object()
                .ok_or_else(|| anyhow!("scene {scene_type} background picture"))?;
            let got_name = call_method(picture, "getName", &[], &mut ctx)?;
            assert_eq!(
                got_name.as_string().map(|text| text.to_std_string_escaped()),
                Some((*name).to_string()),
                "scene {scene_type} reads PoolSet A slot 11 record {scene_type}"
            );
            let got_width = number(&call_method(picture, "getWidth", &[], &mut ctx)?, &mut ctx);
            let got_height = number(&call_method(picture, "getHeight", &[], &mut ctx)?, &mut ctx);
            assert_eq!((got_width, got_height), (width as f64, height as f64));
        }
        // A scene type outside the three scene-table rows keeps the null branch.
        let null = call_method(
            object,
            "getSceneBackgroundImage",
            &[JsValue::from(3.0)],
            &mut ctx,
        )?;
        assert!(null.is_null(), "scene 3 has no scene-table background: {null:?}");
        assert_eq!(scene_background_name(0), Some("titleback"));
        assert_eq!(scene_background_name(1), Some("gameoverback"));
        assert_eq!(scene_background_name(2), Some("endingback"));
        assert!(scene_background_name(9).is_none());
        Ok(())
    }

    #[test]
    fn srpg_playable_ui_selector_resolves_real_pictures() -> Result<()> {
        let provider = provider_fixture();
        let window = resolve_ui_record(0, 0, 0, 0, &provider)?
            .ok_or_else(|| anyhow!("selector 0 group 0 record 0 resolves"))?;
        assert_eq!(window.name, "青ウインドウ改");
        assert_eq!((window.width, window.height), (6, 8));
        assert_eq!(window.kind, MediaKind::Png);

        let cursor = resolve_ui_record(1, 10, 0, 0, &provider)?
            .ok_or_else(|| anyhow!("selector 1 group 10 record 0 resolves"))?;
        assert_eq!(cursor.name, "手型光标");
        assert_eq!((cursor.width, cursor.height), (5, 7));
        assert_eq!(cursor.source_key, "runtime.rts:C:10:0:0");

        assert!(resolve_ui_record(2, 0, 0, 0, &provider)?.is_none(), "selector 2 is null");
        assert!(resolve_ui_record(0, 0, 1, 0, &provider)?.is_none(), "absent record");
        assert!(
            resolve_ui_record(0, 0, 0x8000, 0, &provider)?.is_none(),
            "the signed 16-bit index rejects bit 15"
        );
        let error = resolve_ui_record(1, 10, 0, 1, &provider)
            .expect_err("a division outside the record is named");
        assert!(format!("{error:#}").contains("division 1"), "{error:#}");

        // A decoded graphics record checks its candidate sources by name.
        let record = GraphicsRecord {
            id: 0,
            kind: 0,
            name: "青ウインドウ改".to_string(),
            category: 0,
        };
        assert!(provider.resolve_record(&record)?.is_some());
        Ok(())
    }

    #[test]
    fn srpg_playable_picture_draw_ops_commit_real_sprites() -> Result<()> {
        let _guard = setup_provider();
        let provider = Rc::new(provider_fixture());
        install_provider(Some(Rc::clone(&provider)));

        let mut ctx = new_context();
        let resolved = provider
            .resolve_scene(0)?
            .ok_or_else(|| anyhow!("title background resolves"))?;
        let object = crate::draw::resolved_picture_object(&mut ctx, resolved)?;
        let object = object.as_object().ok_or_else(|| anyhow!("picture object"))?;
        assert_eq!(number(&call_method(object, "getWidth", &[], &mut ctx)?, &mut ctx), 4.0);
        assert_eq!(number(&call_method(object, "getHeight", &[], &mut ctx)?, &mut ctx), 3.0);

        let draw = Rc::new(RefCell::new(DrawState::new([640, 480])));
        draw.borrow_mut().begin_frame();
        {
            let _lend = crate::draw::lend(Rc::clone(&draw));
            let ctx_ref = &mut ctx;
            call_method(object, "draw", &[JsValue::from(10.0), JsValue::from(20.0)], ctx_ref)?;
            call_method(
                object,
                "drawStretch",
                &[
                    JsValue::from(0.0),
                    JsValue::from(0.0),
                    JsValue::from(80.0),
                    JsValue::from(60.0),
                ],
                ctx_ref,
            )?;
            call_method(
                object,
                "drawParts",
                &[
                    JsValue::from(5.0),
                    JsValue::from(5.0),
                    JsValue::from(1.0),
                    JsValue::from(1.0),
                    JsValue::from(2.0),
                    JsValue::from(2.0),
                ],
                ctx_ref,
            )?;
            call_method(
                object,
                "drawStretchParts",
                &[
                    JsValue::from(100.0),
                    JsValue::from(10.0),
                    JsValue::from(20.0),
                    JsValue::from(20.0),
                    JsValue::from(0.0),
                    JsValue::from(0.0),
                    JsValue::from(4.0),
                    JsValue::from(3.0),
                ],
                ctx_ref,
            )?;
            call_method(object, "setAlpha", &[JsValue::from(128.0)], ctx_ref)?;
            call_method(object, "draw", &[JsValue::from(30.0), JsValue::from(40.0)], ctx_ref)?;
        }
        let mut host = PictureHost::default();
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let sprites = put_visuals(&host.commands);
        assert_eq!(sprites.len(), 5, "one sprite per picture call: {:?}", sprites);
        let rects: Vec<_> = sprites
            .iter()
            .map(|(_, sprite)| {
                (
                    sprite.bounds.x,
                    sprite.bounds.y,
                    sprite.bounds.width,
                    sprite.bounds.height,
                    sprite.tint.0[3],
                )
            })
            .collect();
        assert!(rects.contains(&(10, 20, 4, 3, 255)), "{rects:?}");
        assert!(rects.contains(&(0, 0, 80, 60, 255)), "{rects:?}");
        assert!(rects.contains(&(5, 5, 2, 2, 255)), "{rects:?}");
        assert!(rects.contains(&(100, 10, 20, 20, 255)), "{rects:?}");
        assert!(rects.contains(&(30, 40, 4, 3, 128)), "{rects:?}");
        for (_, sprite) in &sprites {
            assert_ne!(
                (sprite.bounds.width, sprite.bounds.height),
                (160, 160),
                "the placeholder frame never appears"
            );
        }
        // The four calls share three uploads: the full encoded picture once and
        // the two source crops.
        assert_eq!(host.uploads.len(), 3, "uploads: {:?}", host.uploads);
        let full = host
            .uploads
            .iter()
            .find(|(_, name, _, _)| name.ends_with(".png") && name.contains("runtime"))
            .ok_or_else(|| anyhow!("full picture upload"))?;
        let decoded = crysirror_image::decode_standard(&full.2)?;
        assert_eq!((decoded.width, decoded.height), (4, 3));
        let crop = host
            .uploads
            .iter()
            .find(|(_, name, _, _)| name.contains("1-1-2x2"))
            .ok_or_else(|| anyhow!("drawParts crop upload"))?;
        let crop_surface = crysirror_image::decode_standard(&crop.2)?;
        assert_eq!((crop_surface.width, crop_surface.height), (2, 2));
        Ok(())
    }

    #[test]
    fn srpg_playable_placeholder_frame_is_rejected() -> Result<()> {
        let _guard = setup_provider();
        let mut ctx = new_context();
        let record = GraphicsRecord {
            id: 0,
            kind: 0,
            name: "青ウインドウ改".to_string(),
            category: 0,
        };
        // Without a provider the legacy synthetic object answers zero size and
        // draws nothing: the old 160x160 window-skin placeholder is gone.
        let object = crate::draw::graphics_picture(&mut ctx, &record)?;
        let object = object.as_object().ok_or_else(|| anyhow!("picture object"))?;
        assert_eq!(number(&call_method(object, "getWidth", &[], &mut ctx)?, &mut ctx), 0.0);
        assert_eq!(number(&call_method(object, "getHeight", &[], &mut ctx)?, &mut ctx), 0.0);

        let draw = Rc::new(RefCell::new(DrawState::new([640, 480])));
        draw.borrow_mut().begin_frame();
        {
            let _lend = crate::draw::lend(Rc::clone(&draw));
            call_method(object, "draw", &[JsValue::from(0.0), JsValue::from(0.0)], &mut ctx)?;
            call_method(
                object,
                "drawParts",
                &[
                    JsValue::from(0.0),
                    JsValue::from(0.0),
                    JsValue::from(0.0),
                    JsValue::from(0.0),
                    JsValue::from(32.0),
                    JsValue::from(32.0),
                ],
                &mut ctx,
            )?;
        }
        let mut host = PictureHost::default();
        assert!(
            !draw.borrow_mut().commit(&mut host, ClientId(1))?,
            "no placeholder visual is committed"
        );
        assert!(
            put_visuals(&host.commands).is_empty(),
            "the draw list stays empty: {:?}",
            host.commands
        );

        // With a provider installed, a record no source backs refuses by name
        // instead of drawing a substitute frame.
        let provider = Rc::new(provider_fixture());
        install_provider(Some(provider));
        let missing = GraphicsRecord {
            id: 99,
            kind: 0,
            name: "missing_picture".to_string(),
            category: 3,
        };
        let object = crate::draw::graphics_picture(&mut ctx, &missing)?;
        let object = object.as_object().ok_or_else(|| anyhow!("picture object"))?;
        let error = call_method(object, "draw", &[JsValue::from(0.0), JsValue::from(0.0)], &mut ctx)
            .expect_err("an unbacked record refuses by name");
        assert!(
            format!("{error}").contains("no resolved picture source"),
            "{error}"
        );
        Ok(())
    }

    fn chip_sheet(id: u32, name: &str, cells: u32) -> crate::draw::ChipSheet {
        let side = cells * 32;
        crate::draw::ChipSheet {
            id,
            name: name.to_string(),
            width: side,
            height: side,
            rgba: vec![0x80; (side * side * 4) as usize],
        }
    }

    fn map_record(cells: Vec<u32>, place_units: [Vec<crate::map_list::PlaceUnit>; 3]) -> crate::map_list::MapRecord {
        crate::map_list::MapRecord {
            index: 1,
            width: 2,
            height: 1,
            sortie_max: 0,
            sortie_positions: Vec::new(),
            chapter: 1,
            color_id: 0,
            battle_setup_displayable: 1,
            map_type: 0,
            map_scroll: 1,
            fixed_background: (0, crate::sound::UNSET_REFERENCE),
            cells_second: vec![0; 2],
            cells,
            tile_text: String::new(),
            custom_script: String::new(),
            kind: 0,
            style: 0x20000,
            name: "OP".to_string(),
            description: String::new(),
            sub_lists: [0, 0, 0, 1, 0, 0],
            place_units,
            tail_events: [0; 6],
            events: Default::default(),
            local_switches: Vec::new(),
            reinforcements: Vec::new(),
            force_sorties: Vec::new(),
            sortie_aggregation: Vec::new(),
            victory_conditions: Vec::new(),
            defeat_conditions: Vec::new(),
            shop_data: Vec::new(),
            tail_units: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            music_handles: crate::map_list::DEFAULT_MUSIC_HANDLES,
            end: 0,
        }
    }

    #[test]
    fn srpg_playable_map_state_booleans_draw_chips() -> Result<()> {
        let _guard = setup_provider();
        crate::script_js::reset_session_scalars();
        let record = map_record(vec![0x2000_0000, 0x2000_0001], [Vec::new(), Vec::new(), Vec::new()]);
        let draw = Rc::new(RefCell::new(DrawState::new([640, 480])));
        draw.borrow_mut().set_map_chip_size([32, 32]);
        draw.borrow_mut().install_chip_sheets(Some(vec![chip_sheet(0, "室外", 2)]));

        let mut ctx = new_context();
        let value = crate::script_js::game_session(Some(&record), None, &mut ctx)?;
        let session = value.as_object().ok_or_else(|| anyhow!("session object"))?;
        let state = |index: f64, ctx: &mut Context| -> Result<f64> {
            let answer = call_method(session, "isMapState", &[JsValue::from(index)], ctx)?;
            Ok(answer.to_number(ctx).unwrap_or(f64::NAN))
        };
        assert_eq!(state(0.0, &mut ctx)?, -1.0, "fresh map state starts clear");
        // The clear state blocks drawMapSet, exactly as the native gate does.
        draw.borrow_mut().begin_frame();
        {
            let _lend = crate::draw::lend(Rc::clone(&draw));
            call_method(
                session,
                "drawMapSet",
                &[JsValue::from(0.0), JsValue::from(0.0)],
                &mut ctx,
            )?;
        }
        let mut host = PictureHost::default();
        assert!(!draw.borrow_mut().commit(&mut host, ClientId(1))?);

        // JS booleans convert through VARIANT_BOOL: true is -1, so the two
        // `_changeMapState(true)` calls set states 0 and 1.
        call_method(
            session,
            "setMapState",
            &[JsValue::from(0.0), JsValue::from(true)],
            &mut ctx,
        )?;
        call_method(
            session,
            "setMapState",
            &[JsValue::from(1.0), JsValue::from(true)],
            &mut ctx,
        )?;
        assert_eq!(state(0.0, &mut ctx)?, 0.0, "boolean true sets state 0");
        assert_eq!(state(1.0, &mut ctx)?, 0.0, "boolean true sets state 1");
        call_method(
            session,
            "setMapState",
            &[JsValue::from(2.0), JsValue::from(true)],
            &mut ctx,
        )?;
        call_method(
            session,
            "setMapState",
            &[JsValue::from(2.0), JsValue::from(false)],
            &mut ctx,
        )?;
        assert_eq!(state(2.0, &mut ctx)?, -1.0, "boolean false clears a state");

        draw.borrow_mut().begin_frame();
        {
            let _lend = crate::draw::lend(Rc::clone(&draw));
            call_method(
                session,
                "drawMapSet",
                &[JsValue::from(0.0), JsValue::from(0.0)],
                &mut ctx,
            )?;
        }
        let mut host = PictureHost::default();
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let sprites = put_visuals(&host.commands);
        assert_eq!(sprites.len(), 2, "both 32x32 cells commit: {:?}", sprites);
        for (_, sprite) in &sprites {
            assert_eq!((sprite.bounds.width, sprite.bounds.height), (32, 32));
        }
        let mut rects: Vec<(i32, i32)> = sprites
            .iter()
            .map(|(_, sprite)| (sprite.bounds.x, sprite.bounds.y))
            .collect();
        rects.sort();
        assert_eq!(rects, vec![(0, 0), (32, 0)]);
        Ok(())
    }

    #[test]
    fn srpg_playable_unit_chip_draws_after_map_state() -> Result<()> {
        let _guard = setup_provider();
        crate::script_js::reset_session_scalars();
        let unit = crate::map_list::PlaceUnit {
            index: 0,
            name: "謎の化け物".to_string(),
            description: "テスト".to_string(),
            map_x: 0,
            map_y: 0,
            level: 1,
            word_54: 0,
            unit_type: 0,
            importance: 7,
            import_src_id: 0xFFFF_FFFF,
            original_motion_color: 0,
            hp: 21,
            exp: 22,
            sortie_state: 0,
            alive_state: 0,
            wait: 0,
            invisible: 0,
            immortal: 0,
            injury: 0,
            action_stop: 0,
            class_up_count: 0,
            item_ids: [0xFFFF_FFFF; 20],
            parameters: [21, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            skill_reference_count: 0,
            custom_script: String::new(),
        };
        let record = map_record(
            vec![0x2000_0000, 0x2000_0000],
            [Vec::new(), vec![unit], Vec::new()],
        );
        let class_list = crate::class_list::ClassList {
            at: 0,
            count: 1,
            records: vec![crate::class_list::ClassRecord {
                index: 0,
                class_type: 0,
                tag: 0,
                word_28: 0,
                motion: (0, 0x20000),
                max_lv: (1, 1),
                word_50: 0,
                word_64: 0,
                word_100: 0xFFFF_FFFF,
                word_138: 1,
                graphics: (0, 0),
                name: "テスト".to_string(),
                description: String::new(),
                text_130: String::new(),
                text_13c: String::new(),
                base: crate::class_list::ParameterTable {
                    present: 1,
                    values: [0; 11],
                },
                growth: crate::class_list::ParameterTable {
                    present: 1,
                    values: [0; 11],
                },
                maximum: [0; 11],
                growth_104: crate::class_list::ParameterTable {
                    present: 1,
                    values: [0; 11],
                },
                prototype: crate::class_list::PrototypeInfo {
                    graphics: (0, 0x20000),
                    name: String::new(),
                    description: String::new(),
                    parameters: [0; 11],
                    tables: Vec::new(),
                },
                references: Vec::new(),
                list_58: Vec::new(),
                list_5c: Vec::new(),
                list_60: Vec::new(),
                list_c4: [Vec::new(), Vec::new(), Vec::new()],
                event_count: 0,
                at: 0,
                size: 0,
            }],
            end: 0,
            unit_list_at: 0,
            unit_count: 0,
        };
        let published = Ok(class_list);
        let mut ctx = new_context();
        crate::script_js::base_data(&[], None, Some(&published), &mut ctx)?;

        let unit_frame = png(192, 320, [0x22, 0x44, 0x66, 0xFF]);
        let draw = Rc::new(RefCell::new(DrawState::new([640, 480])));
        draw.borrow_mut().set_map_chip_size([32, 32]);
        draw.borrow_mut().install_unit_chip_sheets(Some(vec![crate::draw::UnitChipSheet {
            id: 0,
            name: "鳥型".to_string(),
            width: 192,
            height: 320,
            frames: vec![Some(unit_frame)],
        }]));

        let value = crate::script_js::game_session(Some(&record), None, &mut ctx)?;
        let session = value.as_object().ok_or_else(|| anyhow!("session object"))?;
        call_method(
            session,
            "setMapState",
            &[JsValue::from(1.0), JsValue::from(true)],
            &mut ctx,
        )?;
        draw.borrow_mut().begin_frame();
        {
            let _lend = crate::draw::lend(Rc::clone(&draw));
            call_method(
                session,
                "drawUnitSet",
                &[
                    JsValue::from(true),
                    JsValue::from(true),
                    JsValue::from(true),
                    JsValue::from(0.0),
                    JsValue::from(0.0),
                ],
                &mut ctx,
            )?;
        }
        let mut host = PictureHost::default();
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let sprites = put_visuals(&host.commands);
        assert_eq!(sprites.len(), 1, "one 64x64 unit chip: {:?}", sprites);
        let (_, sprite) = &sprites[0];
        assert_eq!((sprite.bounds.width, sprite.bounds.height), (64, 64));
        assert_eq!((sprite.bounds.x, sprite.bounds.y), (-16, -16));
        Ok(())
    }
}
