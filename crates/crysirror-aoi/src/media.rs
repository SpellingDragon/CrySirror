//! Image and audio entry points for the Aoi adapter.
//!
//! The adapter owns no pixel or audio decoder. Images go to the shared
//! `aoi/iph` / `aoi/agf` decoders in `crysirror-formats-arc`; audio goes to the
//! shared `aoi/aog` transform, which removes the engine's `AoiOgg` wrapper and
//! leaves the Ogg bytes the shared decoder in `crysirror-audio` consumes
//! (`decoder::open_memory` with the `ogg` extension). What lives here is the
//! content dispatch the engine's file names do not express and the named
//! failures the VM's draw and sound syscalls need.
//!
//! Nothing is decoded into PCM or pixels by this module's own code, and no
//! byte is written back.

use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{AssetReader, HostServices, MemoryAssetReader};
use crysirror_core::state::ClientId;
use crysirror_image::{DecoderRegistry, ImageDecodeContext, ImageSurface};
use crysirror_resource::{DecodeContext, FileRegistry, io::read_all};

use crate::archive::ENTRY_LIMIT;

/// `AoiOgg` wrapper magic of an `.aog` entry (44-byte header, then `OggS`).
const AOG_MAGIC: &[u8] = b"AoiOgg";
/// Shared file-format ID that strips the `AoiOgg` wrapper.
const AOG_FORMAT: &str = "aoi/aog";

/// Codec the shared decoder runs on [`DecodedAudio::data`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCodec {
    Vorbis,
    Pcm,
}

/// One audio entry with the engine wrapper removed.
///
/// `data` is still encoded: handing it to `HostServices` as an
/// `EncodedAudio`/`AudioAsset` lets the shared decoder do the packet work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedAudio {
    pub codec: AudioCodec,
    pub data: Vec<u8>,
}

/// Decode one image entry through the shared `aoi/iph` or `aoi/agf` decoder.
///
/// The format is chosen by content, not by the entry name: the retail copy
/// names every one of its 2,071 images `*.iph`, and a name-based switch would
/// hide a mislabelled entry instead of failing.
pub fn load_image(name: &str, bytes: &[u8]) -> Result<ImageSurface> {
    ensure!(!bytes.is_empty(), "{name}: empty image entry");
    let registry = DecoderRegistry::default();
    let context = ImageDecodeContext::new(name, &registry);
    let format = if crysirror_formats_arc::images_c::probe("aoi/iph", name, bytes) {
        "aoi/iph"
    } else if crysirror_formats_arc::images_c::probe("aoi/agf", name, bytes) {
        "aoi/agf"
    } else if bytes
        .get(8..12)
        .is_some_and(|magic| magic == b"IPH\0" || magic == b"IPH ")
    {
        // The shared `aoi/iph` probe also requires the `bmp ` marker at 0x38,
        // which is the subtype this profile decodes. An IPH magic without it
        // is a subtype with no decoder here, so it fails by name rather than
        // yielding a blank surface.
        bail!("{name}: unknown IPH subtype (no `bmp ` marker at offset 0x38)");
    } else {
        bail!("{name}: not an aoi/iph or aoi/agf image");
    };
    let surface = crysirror_formats_arc::images_c::decode(format, bytes, &context)
        .with_context(|| format!("{name}: shared {format} decode"))?;
    surface.validate()?;
    Ok(surface)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IphMeta {
    pub x: i32,
    pub y: i32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub colorkey: Option<[u8; 3]>,
}

pub fn parse_iph_meta(bytes: &[u8]) -> Option<IphMeta> {
    if bytes.len() < 0x58 {
        return None;
    }
    if !matches!(bytes.get(8..12), Some(b"IPH\0") | Some(b"IPH "))
        || bytes.get(0x38..0x3c) != Some(b"bmp ")
    {
        return None;
    }
    let u16_at = |off: usize| u16::from_le_bytes([bytes[off], bytes[off + 1]]);
    let x = u16_at(0x48) as i32;
    let y = u16_at(0x4a) as i32;
    let cell_width = u16_at(0x4c) as u32;
    let cell_height = u16_at(0x4e) as u32;
    let raw_key = u16_at(0x54);
    let colorkey = (raw_key != 0xffff && raw_key != 0x0000).then(|| {
        [
            ((raw_key >> 10) & 31) as u8 * 8,
            ((raw_key >> 5) & 31) as u8 * 8,
            (raw_key & 31) as u8 * 8,
        ]
    });
    Some(IphMeta {
        x,
        y,
        cell_width,
        cell_height,
        colorkey,
    })
}

pub fn prepare_iph_frame(
    surface: &ImageSurface,
    meta: Option<IphMeta>,
    slice_cell: bool,
) -> (u32, u32, Option<Vec<u8>>) {
    let (target_w, target_h) = match meta {
        Some(m) if slice_cell && m.cell_width > 0 && m.cell_height > 0 => (
            m.cell_width.min(surface.width),
            m.cell_height.min(surface.height),
        ),
        _ => (surface.width, surface.height),
    };
    let needs_crop = target_w < surface.width || target_h < surface.height;
    let key = meta.and_then(|m| m.colorkey);
    if !needs_crop {
        let Some(k) = key else {
            return (target_w, target_h, None);
        };
        if !surface
            .rgba
            .chunks_exact(4)
            .any(|p| p[0] == k[0] && p[1] == k[1] && p[2] == k[2])
        {
            return (target_w, target_h, None);
        }
    }
    let src_stride = surface.width as usize * 4;
    let dst_row_bytes = target_w as usize * 4;
    let mut out = Vec::with_capacity(target_h as usize * dst_row_bytes);
    for row in 0..target_h as usize {
        let start = row * src_stride;
        out.extend_from_slice(&surface.rgba[start..start + dst_row_bytes]);
    }
    if let Some(k) = key {
        for px in out.chunks_exact_mut(4) {
            if px[0] == k[0] && px[1] == k[1] && px[2] == k[2] {
                px.copy_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    (target_w, target_h, Some(out))
}

pub fn publish_iph_asset(
    host: &mut dyn HostServices,
    client: ClientId,
    visual_id: u32,
    fallback: VfsPath,
    surface: &ImageSurface,
    bytes: &[u8],
    slice_cell: bool,
) -> (VfsPath, u32, u32, Option<IphMeta>) {
    let meta = parse_iph_meta(bytes);
    let (w, h, processed) = prepare_iph_frame(surface, meta, slice_cell);
    let asset = match processed {
        Some(rgba) => host
            .upload_rgba(client, visual_id, w, h, &rgba)
            .unwrap_or(fallback),
        None => fallback,
    };
    (asset, w, h, meta)
}

/// Remove the engine wrapper from one audio entry.
///
/// `.aog` entries keep their Vorbis stream behind a 44-byte `AoiOgg` header;
/// the shared `aoi/aog` transform drops it. `.ogg` and `.wav` entries reach the
/// VM already in their final container and pass through. In both cases the
/// bytes stay encoded; decoding is the shared audio layer's job.
pub fn open_audio(context: &DecodeContext, name: &str, bytes: &[u8]) -> Result<DecodedAudio> {
    ensure!(!bytes.is_empty(), "{name}: empty audio entry");
    if bytes.starts_with(AOG_MAGIC) {
        let mut files = FileRegistry::default();
        crysirror_formats_arc::register_files(&mut files)
            .context("register the shared file transforms")?;
        let reader: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(bytes)));
        let (_, decoded) = files
            .decode(name, reader, Some(AOG_FORMAT), context)
            .with_context(|| format!("{name}: shared {AOG_FORMAT}"))?;
        let data = read_all(decoded.reader.as_ref(), ENTRY_LIMIT)
            .with_context(|| format!("{name}: read the {AOG_FORMAT} payload"))?;
        ensure!(
            data.starts_with(b"OggS"),
            "{name}: {AOG_FORMAT} did not yield an Ogg stream"
        );
        return Ok(DecodedAudio {
            codec: AudioCodec::Vorbis,
            data,
        });
    }
    let codec = if bytes.starts_with(b"OggS") {
        AudioCodec::Vorbis
    } else if bytes.starts_with(b"RIFF") {
        AudioCodec::Pcm
    } else {
        bail!("{name}: not an AoiOgg, Ogg or RIFF WAVE container");
    };
    Ok(DecodedAudio {
        codec,
        data: bytes.to_vec(),
    })
}

/// Entry name one BGM track number addresses.
///
/// `_AgsSoundBgmPlay@4` (`0x1000acd7`) only stores the track in `sound+0x38`;
/// `_AgsSoundRun` turns the pending request into a file name from its
/// extension table (`aog`/`ogg`) and the `wav\bgm%02d.wav` /
/// `midi\bgm%02d.mid` formats, and `Dragon.exe` carries the literal
/// `bgm%02d.ogg` at `0x46e08`. The retail `wav.vfs` holds `bgm02.ogg` ..
/// `bgm13.ogg`, so the OGG form is the one this profile resolves.
pub fn bgm_entry(track: u32) -> String {
    format!("bgm{track:02}.ogg")
}

/// Resolve one BGM track through the mount.
///
/// `_AgsSoundRun` reports a failed open as `BGM(%s)[%d]` and keeps the session
/// running. This adapter resolves the entry up front and fails by name instead,
/// so a copy that carries no such track is visible rather than silently muted.
pub fn bgm_asset(mount: &crate::archive::Mount, track: u32) -> Result<VfsPath> {
    let entry = bgm_entry(track);
    mount
        .read(&entry)
        .with_context(|| format!("BGM track {track} ({entry}) is not in the mount"))?;
    mount
        .audio_path(&entry)
        .with_context(|| format!("BGM track {track} ({entry})"))
}
