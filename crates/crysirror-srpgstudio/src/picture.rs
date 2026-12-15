// SPDX-License-Identifier: MPL-2.0
//! Real picture resolution for UI windows, cursors and scene backgrounds.
//!
//! `root.queryUI`, `root.queryTextUI(...).getUIImage()`,
//! `root.getDefaultMessageLayout`'s picture members and
//! `SceneController.getSceneBackgroundImage` answer a native `Picture`
//! backed by a real image asset. The retail copy stores those pictures in two
//! containers:
//!
//! * selector `0` (UI `graphics >> 16`, text-UI `image >> 16`): `data.dts`
//!   offset-indexed bulk group `15 + group` (`group` 0..=14 spans the group
//!   table's entries 15..=29), records by their stored index;
//! * selector `1`: `runtime.rts` pool set `C` slot `group` (0..=14), records
//!   by pool index; the text-UI records use `option` as the group;
//! * selector `2`: the native resolver `0x48E740` answers null.
//!
//! Scene backgrounds come from the project scene table (`titleback`,
//! `gameoverback`, `endingback`; record ids 0/1/2 are
//! `SceneType.TITLE/GAMEOVER/ENDING`) and resolve to `runtime.rts` pool set
//! `A` slot 11, record index = scene type: the retail slot carries
//! `风景`/`游戏终结`/`片尾` at indices 0/1/2.
//!
//! Each picture is decrypted/read once, decoded once through the shared
//! picture decoder (`crysirror_image::decode_standard`), cached by
//! `(source, index, division)` and handed out as an [`Arc<Picture>`] with a
//! stable id. The draw list carries the id; [`crate::draw::DrawState::commit`]
//! uploads the encoded bytes (or a decoded source crop) once through
//! `HostServices::upload_encoded_image` and emits one `Visual::Sprite`.
//!
//! The provider is installed on the script/draw thread the way
//! [`crate::script_js::install_terrain`] installs the terrain tables: the
//! adapter builds it from the copy's `data.dts` header and `runtime.rts`
//! bytes, and a synthetic fixture installs its own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow, bail, ensure};

use crate::archive::sdts::{self, GroupRecord, Sdts};
use crate::archive::srts::{self, PoolSet};
use crate::crypto::KeySchedule;
use crate::project::{SceneBackgroundRecord, TextUiRecord, UiRecord};

/// One resolved picture: its identity, decoded dimensions, stored image bytes
/// and straight RGBA pixels.
pub struct Picture {
    /// Stable id the draw list carries and the library indexes by.
    pub id: u32,
    /// The source record's name (`getName`), the pool/group record name.
    pub name: String,
    /// Decoded width in pixels (`getWidth`).
    pub width: u32,
    /// Decoded height in pixels (`getHeight`).
    pub height: u32,
    /// The original PNG/JPEG bytes used for the whole-image upload.
    pub encoded: Arc<[u8]>,
    /// Straight RGBA pixels, row-major, used for source crops.
    pub rgba: Arc<[u8]>,
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("encoded_len", &self.encoded.len())
            .finish()
    }
}

/// Where a picture record lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureSource {
    /// `data.dts` offset-indexed bulk group (`15 + UI group` for selector 0).
    BulkGroup { group: u32 },
    /// `runtime.rts` pool set `C` slot (`selector 1`).
    PoolC { slot: u32 },
    /// `runtime.rts` pool set `A` slot (scene backgrounds, slot 11).
    PoolA { slot: u32 },
}

#[derive(Debug)]
struct RuntimePart {
    offset: usize,
    len: usize,
}

#[derive(Debug)]
struct RuntimeRecord {
    index: u32,
    name: String,
    parts: Vec<RuntimePart>,
}

#[derive(Debug)]
struct RuntimePool {
    set: PoolSet,
    slot: u8,
    records: Vec<RuntimeRecord>,
}

#[derive(Debug)]
struct RuntimeSource {
    bytes: Arc<[u8]>,
    pools: Vec<RuntimePool>,
}

struct DataSource {
    path: PathBuf,
    header: Sdts,
    schedule: KeySchedule,
    file: Option<File>,
}

impl fmt::Debug for DataSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataSource")
            .field("path", &self.path)
            .field("groups", &self.header.groups.len())
            .field("file_open", &self.file.is_some())
            .finish()
    }
}

impl DataSource {
    fn open(&mut self) -> Result<()> {
        if self.file.is_none() {
            self.file = Some(File::open(&self.path).with_context(|| {
                format!(
                    "srpgstudio picture: cannot open {} read-only",
                    self.path.display()
                )
            })?);
        }
        Ok(())
    }

    fn read_group(&mut self, group: u32) -> Result<Vec<GroupRecord>> {
        let index = usize::try_from(group)
            .with_context(|| format!("srpgstudio picture: bulk group {group}"))?;
        let start = *self
            .header
            .groups
            .get(index)
            .with_context(|| {
                format!(
                    "srpgstudio picture: bulk group {group} is outside the {}-entry group table",
                    self.header.groups.len()
                )
            })?;
        let end = self
            .header
            .groups
            .get(index + 1)
            .copied()
            .unwrap_or(self.header.payload_end);
        self.open()?;
        let file = self.file.as_mut().expect("the data source was opened");
        let parsed = sdts::read_group(file, start, end)
            .with_context(|| format!("srpgstudio picture: bulk group {group} at {start:#x}..{end:#x}"))?;
        Ok(parsed.records)
    }

    fn read_parts(&mut self, record: &GroupRecord) -> Result<Vec<Vec<u8>>> {
        self.open()?;
        let file = self.file.as_mut().expect("the data source was opened");
        sdts::read_group_parts(file, record, Some(&self.schedule))
            .with_context(|| format!("srpgstudio picture: bulk record {:?}", record.name))
    }
}

/// The decoded picture provider: the `data.dts` bulk source, the indexed
/// `runtime.rts` pools and the per-picture cache.
#[derive(Debug, Default)]
pub struct PictureLibrary {
    data: Option<DataSource>,
    runtime: Option<RuntimeSource>,
    data_groups: HashMap<u32, Arc<Vec<GroupRecord>>>,
    resolved: HashMap<(PictureSource, u32, u32), Option<Arc<Picture>>>,
    by_id: HashMap<u32, Arc<Picture>>,
    next_id: u32,
}

impl PictureLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    /// Install the `data.dts` source used by selector 0 (`bulk group
    /// 15 + group`). The file stays unopened until a selector-0 record is
    /// actually requested.
    pub fn install_data(&mut self, path: PathBuf, header: Sdts, schedule: KeySchedule) {
        self.data = Some(DataSource {
            path,
            header,
            schedule,
            file: None,
        });
        self.invalidate();
    }

    /// Index the `runtime.rts` bytes into owned pool/record tables. The bytes
    /// are the same `Arc` the adapter already read; parsing is bounded.
    pub fn install_runtime(&mut self, bytes: Arc<[u8]>) -> Result<()> {
        let pool = srts::parse(&bytes).context("srpgstudio picture: runtime.rts")?;
        let mut pools = Vec::with_capacity(pool.pools().len());
        for entry in pool.pools() {
            let records = &pool.records()[entry.records.start as usize..entry.records.end as usize];
            let records = records
                .iter()
                .map(|record| RuntimeRecord {
                    index: record.index,
                    name: record.name.clone(),
                    parts: record
                        .parts
                        .iter()
                        .map(|part| RuntimePart {
                            offset: part.offset as usize,
                            len: part.len as usize,
                        })
                        .collect(),
                })
                .collect();
            pools.push(RuntimePool {
                set: entry.set,
                slot: entry.slot,
                records,
            });
        }
        self.runtime = Some(RuntimeSource { bytes, pools });
        self.invalidate();
        Ok(())
    }

    fn invalidate(&mut self) {
        self.data_groups.clear();
        self.resolved.clear();
        self.by_id.clear();
        self.next_id = 0;
    }

    /// Resolve one picture record by source, record index and division (the
    /// picture selector inside a multi-part record). A missing record answers
    /// `Ok(None)` (the native null branch); a malformed source, an out-of-range
    /// division or an undecodable payload fails by name.
    pub fn resolve(
        &mut self,
        source: PictureSource,
        index: u32,
        division: u32,
    ) -> Result<Option<Arc<Picture>>> {
        let key = (source, index, division);
        if let Some(cached) = self.resolved.get(&key) {
            return Ok(cached.clone());
        }
        let loaded = self.load(source, index, division)?;
        let result = match loaded {
            None => None,
            Some((name, encoded)) => Some(self.store(source, index, division, name, encoded)?),
        };
        self.resolved.insert(key, result.clone());
        Ok(result)
    }

    fn load(
        &mut self,
        source: PictureSource,
        index: u32,
        division: u32,
    ) -> Result<Option<(String, Vec<u8>)>> {
        match source {
            PictureSource::BulkGroup { group } => {
                let records = if let Some(records) = self.data_groups.get(&group) {
                    Arc::clone(records)
                } else {
                    let Some(data) = self.data.as_mut() else {
                        bail!(
                            "srpgstudio picture: no data.dts source is installed for bulk group \
                             {group}"
                        );
                    };
                    let records = Arc::new(data.read_group(group)?);
                    self.data_groups.insert(group, Arc::clone(&records));
                    records
                };
                let Some(record) = records.iter().find(|record| record.index == index).cloned()
                else {
                    return Ok(None);
                };
                let data = self.data.as_mut().expect("the data source was installed");
                let parts = data.read_parts(&record)?;
                let Some(part) = parts.get(division as usize) else {
                    bail!(
                        "srpgstudio picture: data.dts bulk group {group} record {index} ({:?}) \
                         division {division} does not exist ({} part(s))",
                        record.name,
                        parts.len()
                    );
                };
                if part.is_empty() {
                    bail!(
                        "srpgstudio picture: data.dts bulk group {group} record {index} ({:?}) \
                         division {division} is empty",
                        record.name
                    );
                }
                Ok(Some((record.name.clone(), part.clone())))
            }
            PictureSource::PoolC { slot } | PictureSource::PoolA { slot } => {
                let (set, max_slot) = match source {
                    PictureSource::PoolC { .. } => (PoolSet::C, 14u32),
                    PictureSource::PoolA { .. } => (PoolSet::A, 15u32),
                    PictureSource::BulkGroup { .. } => unreachable!(),
                };
                ensure!(
                    slot <= max_slot,
                    "srpgstudio picture: runtime pool set {set:?} slot {slot} is outside \
                     0..={max_slot}"
                );
                let Some(runtime) = self.runtime.as_ref() else {
                    bail!(
                        "srpgstudio picture: no runtime.rts source is installed for pool set \
                         {set:?} slot {slot}"
                    );
                };
                let Some(pool) = runtime
                    .pools
                    .iter()
                    .find(|pool| pool.set == set && u32::from(pool.slot) == slot)
                else {
                    bail!("srpgstudio picture: runtime pool set {set:?} carries no slot {slot}");
                };
                let Some(record) = pool.records.iter().find(|record| record.index == index) else {
                    return Ok(None);
                };
                let Some(part) = record.parts.get(division as usize) else {
                    bail!(
                        "srpgstudio picture: runtime pool set {set:?} slot {slot} record {index} \
                         ({:?}) division {division} does not exist ({} part(s))",
                        record.name,
                        record.parts.len()
                    );
                };
                let bytes = runtime
                    .bytes
                    .get(part.offset..part.offset + part.len)
                    .ok_or_else(|| {
                        anyhow!(
                            "srpgstudio picture: runtime pool set {set:?} slot {slot} record \
                             {index} ({:?}) division {division} lies outside the pool bytes",
                            record.name
                        )
                    })?;
                if bytes.is_empty() {
                    bail!(
                        "srpgstudio picture: runtime pool set {set:?} slot {slot} record {index} \
                         ({:?}) division {division} is empty",
                        record.name
                    );
                }
                Ok(Some((record.name.clone(), bytes.to_vec())))
            }
        }
    }

    fn store(
        &mut self,
        source: PictureSource,
        index: u32,
        division: u32,
        name: String,
        encoded: Vec<u8>,
    ) -> Result<Arc<Picture>> {
        let surface = crysirror_image::decode_standard(&encoded).with_context(|| {
            format!(
                "srpgstudio picture: {source:?} index {index} division {division} ({name:?}) \
                 does not decode as a picture"
            )
        })?;
        ensure!(
            surface.width > 0 && surface.height > 0,
            "srpgstudio picture: {source:?} index {index} division {division} ({name:?}) \
             decoded to an empty image"
        );
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .context("srpgstudio picture: the picture id space is exhausted")?;
        let picture = Arc::new(Picture {
            id,
            name,
            width: surface.width,
            height: surface.height,
            encoded: Arc::from(encoded.into_boxed_slice()),
            rgba: Arc::from(surface.rgba.into_boxed_slice()),
        });
        self.by_id.insert(id, Arc::clone(&picture));
        Ok(picture)
    }

    /// Resolve a UI-grammar picture: `selector` 0 addresses `data.dts` bulk
    /// group `15 + group`, selector 1 addresses `runtime.rts` pool set C slot
    /// `group`, and any other selector (the native resolver's null branch)
    /// answers null.
    pub fn resolve_ui(
        &mut self,
        selector: u32,
        group: u32,
        index: u32,
        division: u32,
    ) -> Result<Option<Arc<Picture>>> {
        match selector {
            0 => {
                ensure!(
                    group <= 14,
                    "srpgstudio picture: UI selector 0 group {group} is outside 0..=14"
                );
                self.resolve(PictureSource::BulkGroup { group: 15 + group }, index, division)
            }
            1 => {
                ensure!(
                    group <= 14,
                    "srpgstudio picture: UI selector 1 group {group} is outside runtime pool \
                     set C slots 0..=14"
                );
                self.resolve(PictureSource::PoolC { slot: group }, index, division)
            }
            _ => Ok(None),
        }
    }
}

thread_local! {
    /// The picture library installed for the script/draw calls on this thread.
    static INSTALLED: RefCell<Option<PictureLibrary>> = const { RefCell::new(None) };
}

/// Install the picture provider for this thread; `None` clears it.
pub fn install(library: Option<PictureLibrary>) {
    INSTALLED.with(|slot| *slot.borrow_mut() = library);
}

/// Run `f` against the installed picture provider.
pub fn with_library<R>(f: impl FnOnce(&mut PictureLibrary) -> Result<R>) -> Result<R> {
    INSTALLED.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(library) = borrow.as_mut() else {
            bail!(
                "srpgstudio picture: the picture provider is not installed on this thread \
                 (no data.dts/runtime.rts source)"
            );
        };
        f(library)
    })
}

/// Look up a previously resolved picture by its stable id.
pub fn picture_by_id(id: u32) -> Result<Option<Arc<Picture>>> {
    with_library(|library| Ok(library.by_id.get(&id).cloned()))
}

/// Resolve one UI-table record through the installed provider.
pub fn resolve_ui_record(record: &UiRecord) -> Result<Option<Arc<Picture>>> {
    if record.graphics_selector() > 1 {
        return Ok(None);
    }
    with_library(|library| {
        library.resolve_ui(
            record.graphics_selector(),
            record.group,
            record.graphics_index(),
            record.image_selector(),
        )
    })
}

/// Resolve one text-UI record's `getUIImage` through the installed provider.
pub fn resolve_text_ui_record(record: &TextUiRecord) -> Result<Option<Arc<Picture>>> {
    if record.image >> 16 > 1 {
        return Ok(None);
    }
    with_library(|library| {
        library.resolve_ui(
            record.image >> 16,
            record.option,
            record.image & 0xFFFF,
            record.image_group,
        )
    })
}

/// Resolve the scene background of one scene table record through the
/// installed provider: `runtime.rts` pool set A slot `record.group`, record
/// index `record.id` (0/1/2 for title/gameover/ending), division 0.
pub fn resolve_scene_background(
    scene_type: u32,
    record: &SceneBackgroundRecord,
) -> Result<Option<Arc<Picture>>> {
    ensure!(
        record.id == scene_type,
        "srpgstudio picture: scene table record {:?} carries id {}, not scene type {scene_type}",
        record.key,
        record.id
    );
    with_library(|library| library.resolve(PictureSource::PoolA { slot: record.group }, record.id, 0))
}
