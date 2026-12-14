//! A headless `HostServices` double that records what the machine submits.
//!
//! This is the "no GPU" half of the leaf: it proves which commands the script
//! layer asks for without building the desktop stack. Pixel work still goes
//! through the shared decoder, so a recorded draw can be checked for a real
//! surface rather than trusted.
//!
//! The asset namespace and the media service are the same kind of double: the
//! host answers with the fixture bytes it was given, records which capability
//! path the adapter opened, and advances a scripted `MediaPhase`. It never
//! decodes a picture, so a test can only assert what the adapter asked the
//! shared service for; the decoder itself is the runtime's.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::service::{
    AssetReader, ClientStorage, FileSystem, FontHandle, FontInfo, FontJob, FontLibrary,
    FontLoadSpec, FontLoadState, HostServices, LogReceipt, MediaFrame, MediaInfo, MediaPhase,
    MediaRequest, MediaSourceOptions,
};
use crysirror_core::state::{ClientId, Command};

/// Records submitted commands and answers the clock deterministically.
#[derive(Default)]
pub struct RecordingHost {
    commands: Vec<Command>,
    clock: u64,
    face: Option<&'static str>,
    fonts_unavailable: bool,
    logs: Vec<String>,
    /// Fixture asset bytes, keyed by capability-relative path.
    assets: BTreeMap<String, Vec<u8>>,
    /// Relative paths the adapter opened through the client storage.
    opened_assets: Arc<Mutex<Vec<String>>>,
    /// Scripted media lifecycle per media id.
    media: BTreeMap<u32, RecordingMedia>,
    /// Bytes the adapter handed to `media_reader`, per media id.
    media_sources: BTreeMap<u32, Vec<u8>>,
    /// Options each `media_reader` call carried, per media id.
    media_options: BTreeMap<u32, MediaSourceOptions>,
    /// Every media request the adapter sent, in order.
    media_requests: Vec<MediaRequest>,
}

/// The lifecycle facts of one scripted media resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RecordingMedia {
    phase: MediaPhase,
    position_ms: u64,
    published_frames: u64,
    revision: u64,
    size: Option<[u32; 2]>,
}

impl Default for RecordingMedia {
    fn default() -> Self {
        Self {
            phase: MediaPhase::Loading,
            position_ms: 0,
            published_frames: 0,
            revision: 0,
            size: None,
        }
    }
}

impl RecordingHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn take(&mut self) -> Vec<Command> {
        core::mem::take(&mut self.commands)
    }

    /// Advance the fake clock; the machine never reads wall time.
    pub fn set_clock(&mut self, ms: u64) {
        self.clock = ms;
    }

    /// Publish one catalogue face answering [`crate::native::MESSAGE_FACE`].
    pub fn with_face(mut self, alias: &'static str) -> Self {
        self.face = Some(alias);
        self
    }

    /// Refuse the font-catalogue handle, the way a host without font
    /// services answers.
    pub fn without_font_catalogue(mut self) -> Self {
        self.fonts_unavailable = true;
        self
    }

    pub fn logs(&self) -> &[String] {
        &self.logs
    }

    /// Answer the client asset namespace with these fixture files.
    ///
    /// Keys are capability-relative paths (`dragon.ogv` for a loose file in the
    /// game directory). The double never reads the disk, so a test states
    /// exactly what the adapter can open.
    pub fn with_assets(mut self, assets: &[(&str, &[u8])]) -> Self {
        for (name, bytes) in assets {
            self.assets.insert((*name).to_string(), bytes.to_vec());
        }
        self
    }

    /// Relative paths the adapter opened through the client storage, in order.
    pub fn opened_assets(&self) -> Vec<String> {
        self.opened_assets
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Bytes the adapter handed to `media_reader` for `id`.
    pub fn media_source(&self, id: u32) -> Option<&[u8]> {
        self.media_sources.get(&id).map(Vec::as_slice)
    }

    /// Options the adapter's `media_reader` call carried for `id`.
    pub fn media_options(&self, id: u32) -> Option<MediaSourceOptions> {
        self.media_options.get(&id).copied()
    }

    /// True while the scripted media resource exists.
    pub fn media_open(&self, id: u32) -> bool {
        self.media.contains_key(&id)
    }

    /// The scripted phase, or `None` once the resource was removed.
    pub fn media_phase(&self, id: u32) -> Option<MediaPhase> {
        self.media.get(&id).map(|media| media.phase)
    }

    /// Every media request the adapter sent, in order.
    pub fn media_requests(&self) -> &[MediaRequest] {
        &self.media_requests
    }

    /// Publish one more picture: the phase becomes `Playing` and the size,
    /// frame count and revision advance the way the runtime publishes them.
    pub fn publish_media_frame(&mut self, id: u32) {
        if let Some(media) = self.media.get_mut(&id) {
            media.phase = MediaPhase::Playing;
            media.size.get_or_insert([2, 2]);
            media.position_ms += 40;
            media.published_frames += 1;
            media.revision += 1;
        }
    }

    /// Move a scripted resource to a terminal or paused phase.
    pub fn set_media_phase(&mut self, id: u32, phase: MediaPhase) {
        if let Some(media) = self.media.get_mut(&id) {
            media.phase = phase;
        }
    }
}

struct Faces {
    alias: Option<&'static str>,
}

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        Err(crysirror_core::Error::Unsupported(
            "recording host font registration",
        ))
    }

    fn status(&self, _: FontJob) -> crysirror_core::Result<FontLoadState> {
        Err(crysirror_core::Error::Unsupported(
            "recording host font status",
        ))
    }

    fn is_loaded(&self, _: &str) -> crysirror_core::Result<bool> {
        Ok(false)
    }

    fn release_job(&self, _: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn release_font(&self, _: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn resolve(&self, _: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }

    fn resolve_alias(&self, name: &str) -> crysirror_core::Result<Option<String>> {
        Ok(self
            .alias
            .filter(|_| name == crate::native::MESSAGE_FACE)
            .map(str::to_owned))
    }
}

impl FileSystem for RecordingHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("recording host files"))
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

impl HostServices for RecordingHost {
    fn submit(&mut self, _client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.commands.extend_from_slice(commands);
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.clock
    }

    fn font_library(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<std::sync::Arc<dyn FontLibrary>> {
        if self.fonts_unavailable {
            return Err(crysirror_core::Error::Unsupported(
                "recording host font catalogue",
            ));
        }
        Ok(std::sync::Arc::new(Faces { alias: self.face }))
    }

    fn append_log(
        &mut self,
        client: ClientId,
        message: &str,
    ) -> crysirror_core::Result<LogReceipt> {
        self.logs.push(message.to_string());
        Ok(LogReceipt {
            client,
            sequence: self.logs.len() as u64,
        })
    }

    fn storage(&mut self, _client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        Ok(Arc::new(RecordingAssets {
            files: self.assets.clone(),
            opened: self.opened_assets.clone(),
        }))
    }

    fn media_reader(
        &mut self,
        _client: ClientId,
        id: u32,
        source: Arc<dyn AssetReader>,
        options: MediaSourceOptions,
    ) -> crysirror_core::Result<VfsPath> {
        let length = source.len()?;
        if length > (1 << 20) {
            return Err(crysirror_core::Error::Limit(
                "recording host media source budget",
            ));
        }
        let mut bytes = vec![0u8; length as usize];
        let mut offset = 0;
        while offset < bytes.len() {
            let read = source.read_at(offset as u64, &mut bytes[offset..])?;
            if read == 0 {
                return Err(crysirror_core::Error::Io(format!(
                    "recording host media source ended at {offset} of {length} bytes"
                )));
            }
            offset += read;
        }
        self.media_sources.insert(id, bytes);
        self.media_options.insert(id, options);
        self.media.insert(id, RecordingMedia::default());
        VfsPath::new(
            Capability::Asset,
            &format!("__surface/{}", MEDIA_SURFACE_BASE + id),
        )
    }

    fn media_info(
        &self,
        _client: ClientId,
        id: u32,
    ) -> crysirror_core::Result<MediaInfo> {
        let media = self.media.get(&id).ok_or(crysirror_core::Error::NotFound)?;
        Ok(MediaInfo {
            phase: media.phase,
            position_ms: media.position_ms,
            published_frames: media.published_frames,
            paused: false,
            frame_ms: 40,
            size: media.size,
            duration_ms: media.size.map(|_| 400),
        })
    }

    fn media_frame(
        &self,
        _client: ClientId,
        id: u32,
    ) -> crysirror_core::Result<Option<MediaFrame>> {
        let media = self.media.get(&id).ok_or(crysirror_core::Error::NotFound)?;
        let Some(size) = media.size.filter(|_| media.published_frames > 0) else {
            return Ok(None);
        };
        let rgba = vec![0u8; size[0] as usize * size[1] as usize * 4];
        MediaFrame::new(size, rgba, media.revision, media.position_ms as i64).map(Some)
    }

    fn media_request(
        &mut self,
        _client: ClientId,
        request: MediaRequest,
    ) -> crysirror_core::Result<VfsPath> {
        let id = request.id();
        if !self.media.contains_key(&id) {
            return Err(crysirror_core::Error::NotFound);
        }
        match &request {
            MediaRequest::Remove { id } => {
                self.media.remove(id);
            }
            MediaRequest::Stop { id } => {
                if let Some(media) = self.media.get_mut(id) {
                    media.phase = MediaPhase::Stopped;
                }
            }
            _ => {}
        }
        self.media_requests.push(request);
        VfsPath::new(
            Capability::Asset,
            &format!("__surface/{}", MEDIA_SURFACE_BASE + id),
        )
    }
}

/// Surface slot base the shared runtime gives media id `n`
/// (`__surface/<0x71000000 + n>`).
pub const MEDIA_SURFACE_BASE: u32 = 0x7100_0000;

/// The client asset namespace the double answers.
struct RecordingAssets {
    files: BTreeMap<String, Vec<u8>>,
    opened: Arc<Mutex<Vec<String>>>,
}

impl ClientStorage for RecordingAssets {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.files
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(&self, _path: &VfsPath, _data: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }

    fn remove(&self, _path: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }

    fn list(&self, _mount: Capability, _dir: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn open_asset(&self, path: &VfsPath) -> crysirror_core::Result<Arc<dyn AssetReader>> {
        self.opened
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(path.relative().to_string());
        let bytes = self.read(path)?;
        Ok(Arc::new(crysirror_core::service::MemoryAssetReader(
            Arc::from(bytes),
        )))
    }
}
