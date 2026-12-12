//! Native `video` playback over the shared `HostServices::media_*` service.
//!
//! Each `video` tag opens one movie clip (from the mounted `pf8` pack as a
//! decrypted random-access stream or from the client asset capability),
//! binds it to the shared media service (`HostServices::media_reader`), and
//! submits one full-screen sprite over all stage layers (`z = i32::MAX`).
//! Every host step polls `media_info`, `media_frame`, `media_image` and
//! `media_audio_clock`, and yields `WaitForInput` until the stream reaches
//! `MediaPhase::Ended` / `Stopped` or a skip input arrives, then removes the
//! visual node and releases the media slot.

use crate::pfs::Pack;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::Error;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    AssetReader, HostServices, MediaAudioClock, MediaPhase, MediaRequest, MediaSourceOptions,
};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode};
use crysirror_resource::Archive;
use std::sync::Arc;

/// Per-client media slot reserved for the exclusive `video` player.
pub const VIDEO_MEDIA_ID: u32 = 0;

/// Live movie playback task owned by `Machine`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTask {
    name: String,
    entry: String,
    asset: String,
    media: u32,
    visual: u32,
    allow_skip: bool,
    revision: u64,
    frames: u64,
    last_pts_ms: Option<i64>,
    last_size: Option<[u32; 2]>,
    audio_clock_ms: Option<u64>,
}

/// Result of advancing a running [`VideoTask`] by one host frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoTick {
    Playing,
    Finished,
}

impl VideoTask {
    /// Resolves `name`, opens its stream, binds it to `HostServices::media_reader`,
    /// and publishes a full-screen sprite node on the shared scene.
    pub fn start(
        host: &mut dyn HostServices,
        pack: &Pack,
        client: ClientId,
        canvas: [u32; 2],
        name: &str,
        visual: u32,
        allow_skip: bool,
        options: MediaSourceOptions,
    ) -> Result<Self> {
        let (entry, reader) = open_video(host, pack, client, name)?;
        let media = VIDEO_MEDIA_ID;
        let surface = host
            .media_reader(client, media, reader, options)
            .with_context(|| format!("video `{name}` (`{entry}`): shared media service"))?;
        ensure!(
            surface.mount() == Mount::Asset,
            "video `{name}` (`{entry}`): shared media service returned non-asset surface `{}`",
            surface.relative()
        );
        let node = VisualNode {
            z: i32::MAX,
            visual: Visual::Sprite(Sprite {
                asset: surface.clone(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: canvas[0],
                    height: canvas[1],
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        if let Err(error) = host.submit(client, &[Command::PutVisual { id: visual, node }]) {
            let _ = host.media_request(client, MediaRequest::Remove { id: media });
            return Err(anyhow::Error::from(error))
                .with_context(|| format!("video `{name}` (`{entry}`): publish cutscene"));
        }
        Ok(Self {
            name: name.to_string(),
            entry,
            asset: surface.relative().to_string(),
            media,
            visual,
            allow_skip,
            revision: 0,
            frames: 0,
            last_pts_ms: None,
            last_size: None,
            audio_clock_ms: None,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn entry(&self) -> &str {
        &self.entry
    }

    pub fn asset(&self) -> &str {
        &self.asset
    }

    pub fn visual(&self) -> u32 {
        self.visual
    }

    pub fn allow_skip(&self) -> bool {
        self.allow_skip
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn last_pts_ms(&self) -> Option<i64> {
        self.last_pts_ms
    }

    pub fn last_size(&self) -> Option<[u32; 2]> {
        self.last_size
    }

    pub fn audio_clock_ms(&self) -> Option<u64> {
        self.audio_clock_ms
    }

    /// Advances playback by one host frame: checks decoder status/failure,
    /// polls frame/image/audio clock updates, and checks skip input.
    pub fn tick(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        skip_pressed: bool,
    ) -> Result<VideoTick> {
        let info = host
            .media_info(client, self.media)
            .with_context(|| format!("video `{}` (`{}`)", self.name, self.entry))?;
        if info.phase == MediaPhase::Failed {
            bail!(
                "video `{}` (`{}`) failed in the shared media decoder",
                self.name,
                self.entry
            );
        }
        if matches!(info.phase, MediaPhase::Ended | MediaPhase::Stopped) {
            self.frames = info.published_frames.max(self.frames);
            return Ok(VideoTick::Finished);
        }
        if let Some(size) = info.size {
            self.last_size = Some(size);
        }
        if let Some(frame) = host
            .media_frame(client, self.media)
            .with_context(|| format!("video `{}` (`{}`)", self.name, self.entry))?
        {
            if frame.revision != self.revision {
                self.revision = frame.revision;
                self.frames = self.frames.saturating_add(1);
                self.last_pts_ms = Some(frame.pts_ms);
                self.last_size = Some(frame.size());
                match host.media_image(client, self.media) {
                    Ok(Some(image)) => {
                        self.last_size = Some(image.size());
                    }
                    Ok(None) | Err(Error::Unsupported(_)) => {}
                    Err(error) => {
                        return Err(anyhow::Error::from(error)).with_context(|| {
                            format!("video `{}` (`{}`): media_image", self.name, self.entry)
                        });
                    }
                }
            }
        }
        match host.media_audio_clock(client, self.media) {
            Ok(MediaAudioClock::Playing(ms)) => self.audio_clock_ms = Some(ms),
            Ok(MediaAudioClock::Inactive | MediaAudioClock::NoTrack)
            | Err(Error::Unsupported(_)) => {}
            Err(error) => {
                return Err(anyhow::Error::from(error)).with_context(|| {
                    format!("video `{}` (`{}`): media_audio_clock", self.name, self.entry)
                });
            }
        }
        self.frames = self.frames.max(info.published_frames);
        if self.allow_skip && skip_pressed {
            return Ok(VideoTick::Finished);
        }
        Ok(VideoTick::Playing)
    }

    /// Removes the cutscene sprite and releases the shared media slot.
    pub fn finish(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        let scene = host.submit(client, &[Command::RemoveVisual { id: self.visual }]);
        let media = host.media_request(client, MediaRequest::Remove { id: self.media });
        scene.with_context(|| format!("video `{}`: remove visual node", self.name))?;
        media.with_context(|| format!("video `{}`: release media slot", self.name))?;
        Ok(())
    }
}

/// Builds candidate asset paths for one `video` tag `file` attribute.
///
/// Transcoded Ogg/Theora companions (`.ogv`) take precedence over the raw
/// container spelling when an extension is present so staged companion clips
/// override legacy containers; extensionless names try `.ogv`, `.mp4`, `.mpg`,
/// `.avi`, and finally the bare name.
pub fn video_candidates(name: &str) -> Result<Vec<String>> {
    let normal = name.replace('\\', "/");
    ensure!(
        !normal.is_empty() && normal.len() <= 260,
        "tag `video`: invalid movie path length `{name}`"
    );
    ensure!(
        !normal.starts_with('/') && !normal.contains(':') && !normal.contains('\0'),
        "tag `video`: `{name}` is not a relative pack/asset path"
    );
    let file = normal.rsplit('/').next().unwrap_or(normal.as_str());
    let directory = &normal[..normal.len() - file.len()];
    let stem = match file.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => Some(stem),
        _ => None,
    };
    let mut out = Vec::new();
    let mut push = |candidate: String| {
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    match stem {
        Some(stem) => {
            push(format!("{directory}{stem}.ogv"));
            push(normal);
        }
        None => {
            for ext in ["ogv", "mp4", "mpg", "avi"] {
                push(format!("{normal}.{ext}"));
            }
            push(normal);
        }
    }
    Ok(out)
}

fn open_video(
    host: &mut dyn HostServices,
    pack: &Pack,
    client: ClientId,
    name: &str,
) -> Result<(String, Arc<dyn AssetReader>)> {
    let candidates = video_candidates(name)?;
    let storage = match host.storage(client) {
        Ok(storage) => Some(storage),
        Err(Error::Unsupported(_)) => None,
        Err(error) => {
            return Err(anyhow::Error::from(error))
                .with_context(|| format!("video `{name}`: client asset storage"));
        }
    };
    let mut tried = Vec::new();
    for candidate in candidates {
        if pack.resolve(&candidate).is_some() {
            let reader = pack
                .open_reader(&candidate)
                .with_context(|| format!("video `{name}`: open packed `{candidate}`"))?;
            let length = reader
                .len()
                .with_context(|| format!("video `{name}`: `{candidate}` length"))?;
            ensure!(
                length > 0,
                "video `{name}`: `{candidate}` in pack is empty"
            );
            return Ok((candidate, reader));
        }
        if let Some(storage) = &storage {
            if let Ok(path) = VfsPath::new(Mount::Asset, &candidate) {
                match storage.open_asset(&path) {
                    Ok(reader) => {
                        let length = reader
                            .len()
                            .with_context(|| format!("video `{name}`: `{candidate}` length"))?;
                        ensure!(
                            length > 0,
                            "video `{name}`: `{candidate}` is empty"
                        );
                        return Ok((candidate, reader));
                    }
                    Err(Error::NotFound) | Err(Error::Unsupported(_)) => {
                        tried.push(candidate);
                        continue;
                    }
                    Err(error) => {
                        return Err(anyhow::Error::from(error))
                            .with_context(|| format!("video `{name}`: open `{candidate}`"));
                    }
                }
            }
        }
        tried.push(candidate);
    }
    bail!(
        "video `{name}` was not found in the mounted pack or client asset storage (tried {})",
        tried.join(", ")
    )
}
