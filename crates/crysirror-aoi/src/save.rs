//! `dragon.sav\dragon%02d.dat` save-slot containers.
//!
//! The save body `0x4228ec` calls `0x408d60(name, ground+0x33a0, 0x44450)`.
//! `0x408d89` encodes the ground block through
//! `0x434b40(src, size, 0x10001f4, &out, &header, 0, 0)`, locks the encoded
//! handle and XORs every byte with `0x94` (`0x408e38`) before
//! `CreateFileA`/`WriteFile`. The load body `0x408f3f` reads the file through
//! `_AoiVfsCreateFile`/`ReadFile`, XORs it back (`0x408fca`), decodes through
//! `0x438130` and only then accepts the result when the header's decoded
//! length equals `0x44450` (`0x409001`) before copying the ground block out.
//!
//! Container layout (little-endian, header read at `0x4381aa`):
//!
//! ```text
//! 13-byte header  { u32 decoded_len; u32 total_len; u32 block_size; u8 flags }
//! block stream    (flags & 1 == 0): repeated
//!   { u32 payload_len; u8 block_flags } [u32 aux_len when block_flags & 0x10]
//!   payload_len bytes
//! stored payload  (flags & 1 == 1): decoded_len raw bytes (`0x435450`)
//! ```
//!
//! * `decoded_len` is the uncompressed length: `0x434e6d` stores the source
//!   size and `0x409001` compares it with `0x44450`. Only the ground block is
//!   a slot's payload; the adapter refuses any other decoded length.
//! * `total_len` includes the 13-byte header; the decoder requires it to equal
//!   the stream length (`0x4381c4`).
//! * `block_size` is the encoder's block size (`0x4352f8`); the decoder uses
//!   it only to allocate the auxiliary buffer for `flags & 2`
//!   (`0x438295`), so a raw-block stream never reads it.
//! * `flags` bit0 marks a stored object (`0x435450` writes 1: header plus the
//!   raw payload, no block headers); bit1 is OR-ed in when some block uses
//!   the auxiliary buffer (`0x435125`). `0x438130` reads no other bit.
//! * `block_flags` low nibble is the sub-code id: 0 copies the payload into
//!   the output (`0x438408`), 1 dispatches `0x438d10`/`0x438f69` and 2
//!   dispatches `0x438990`/`0x438adf`. Bit `0x20` selects the second variant
//!   of that dispatch pair and bit `0x10` routes the payload through the
//!   shared auxiliary buffer (`0x438730` merge into the output).
//!
//! The sub-code bodies are not ported (the 03.15 design gate records their
//! algorithms as unknown). [`SlotContainer::decode`] reads the stored form
//! and block streams whose blocks are raw copies; every other sub-code fails
//! by name and nothing is written halfway. [`SlotContainer::encode`] writes
//! the block stream the native encoder starts from: `0x400`-byte blocks on
//! the raw-copy fallback (`0x43550b` seeds each block with sub-code 0 and
//! replaces it only when a sub-code produced a shorter payload; for the
//! `0x44450` ground block the `0x10001f4` level yields
//! `0x400`-clamped blocks, `0x434d40`).
//!
//! `dragon.sav` also holds two non-slot files with the same container:
//! `dragon.dat` is the container alone (retail 233 bytes, header declaring
//! `0x339c` decoded bytes, block sub-code 1) and `dragon.red` prefixes it with
//! [`RED_MAGIC`] (`ARead8\0\0`) and two opaque u32 header words (retail
//! 1548 bytes, header declaring `0x1b80`, block sub-code 2). Neither carries
//! the `0x94` XOR, so [`RecordContainer`] and [`RedSave`] decode them without
//! it and [`SessionSave`] imports and exports the pair. Their payload field
//! layouts are still unread; the container is what this module owns.

use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::ClientStorage;

/// Directory the slot files live in (`0x4491d8`: `dragon.sav\dragon%02d.dat`).
pub const SLOT_DIRECTORY: &str = "dragon.sav";

/// The ten rows one `GameSave` page shows (`0x421f23`: `page*0xa + i`).
pub const SLOT_SLOTS: usize = 10;

/// The ten page tabs `sav_%c01..c10` address (`0x4227c6`: a tab hit stores
/// its index in `ground+0x34`).
pub const SLOT_PAGES: usize = 10;

/// One hundred slots: ten pages of ten rows. The occupancy bytes live at
/// `work+0x10 .. work+0x74` (one per slot, before the `work+0x74` loaded
/// flag) and `0x4228ec` writes `dragon%02d.dat` with `work+0xc = page*10+row`.
pub const SLOT_TOTAL: usize = SLOT_PAGES * SLOT_SLOTS;

/// Native file path of one slot (`dragon%02d.dat`), relative to the save
/// namespace. The slot index is `page*10 + row` (`0x422321`/`0x422354`),
/// 0-based: `0x4228ec` prints `work+0xc` through `0x4491d8` unchanged.
pub fn slot_entry(slot: usize) -> Result<String> {
    ensure!(
        slot < SLOT_TOTAL,
        "save slot {slot} is outside the ten-page, {SLOT_TOTAL}-slot table"
    );
    Ok(format!("{SLOT_DIRECTORY}/dragon{slot:02}.dat"))
}

/// Capability path of one slot in the client's writable save namespace.
pub fn slot_path(slot: usize) -> Result<VfsPath> {
    VfsPath::new(Mount::Save, &slot_entry(slot)?)
        .with_context(|| format!("save slot {slot} capability path"))
}

/// Capability path of the `dragon.sav` directory itself.
pub fn slot_directory() -> Result<VfsPath> {
    VfsPath::new(Mount::Save, SLOT_DIRECTORY).context("dragon.sav capability path")
}

/// The non-slot session file (`dragon.sav\dragon.dat`).
///
/// It carries the same 13-byte header and block stream as a slot but no `0x94`
/// XOR and no `0x44450` ground-block restriction: the retail copy is 233 bytes
/// whose header declares `0x339c` (`13212`) decoded bytes and whose single
/// block uses sub-code 1.
pub const DAT_ENTRY: &str = "dragon.sav/dragon.dat";

/// The magic-prefixed system file (`dragon.sav\dragon.red`).
///
/// Retail: `ARead8\0\0`, two u32 header words (`220`, `200`), then a container
/// whose header declares `0x1b80` (`7040`) decoded bytes and whose single block
/// uses sub-code 2. File length `0x60c` (`1548`) is `16 + 1532`.
pub const RED_ENTRY: &str = "dragon.sav/dragon.red";

/// Version marker of `dragon.red` (`ARead8\0\0`).
pub const RED_MAGIC: &[u8; 8] = b"ARead8\0\0";

/// Magic plus the two u32 header words before the `dragon.red` container.
pub const RED_PREFIX_LEN: usize = 16;

/// Capability path of `dragon.sav\dragon.dat`.
pub fn dat_path() -> Result<VfsPath> {
    VfsPath::new(Mount::Save, DAT_ENTRY).context("dragon.dat capability path")
}

/// Capability path of `dragon.sav\dragon.red`.
pub fn red_path() -> Result<VfsPath> {
    VfsPath::new(Mount::Save, RED_ENTRY).context("dragon.red capability path")
}

/// Per-byte XOR applied to the whole encoded container (`0x408e38` write,
/// XOR `0x408fca` read).
pub const SLOT_XOR_KEY: u8 = 0x94;

/// Decoded length of the slot payload: one ground block (`0x44450`).
pub const GROUND_BLOCK_LEN: usize = 0x44450;

/// `{ u32 decoded_len; u32 total_len; u32 block_size; u8 flags }`.
pub const SLOT_HEADER_LEN: usize = 13;

/// `{ u32 payload_len; u8 block_flags }` before each block payload.
pub const BLOCK_HEADER_LEN: usize = 5;

/// Encoder block size for the ground block: `ceil(0x44450 / 501)` is 559,
/// clamped up to `0x400` at `0x434d40`.
pub const SLOT_BLOCK_SIZE: usize = 0x400;

/// `flags` bit0: the payload is stored raw after the header (`0x435450`).
pub const SLOT_FLAG_STORED: u8 = 0x01;

/// `flags` bit1: at least one block uses the auxiliary buffer (`0x435125`).
pub const SLOT_FLAG_AUX: u8 = 0x02;

/// `block_flags` bit4: the payload goes through the auxiliary buffer.
pub const BLOCK_FLAG_AUX: u8 = 0x10;

/// `block_flags` bit5: the alternate variant of the block's sub-code.
pub const BLOCK_FLAG_ALT: u8 = 0x20;

/// The 13-byte container header as the decoder reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotHeader {
    /// Uncompressed length; a slot carries exactly [`GROUND_BLOCK_LEN`].
    pub decoded_len: u32,
    /// Encoded length including this header (`0x4381c4`).
    pub total_len: u32,
    /// Encoder block size (`0x4352f8`); sizes the auxiliary buffer only.
    pub block_size: u32,
    /// Container flags: bit0 stored, bit1 auxiliary buffer in use.
    pub flags: u8,
}

/// One `dragon%02d.dat` slot: the header and the decoded ground block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotContainer {
    header: SlotHeader,
    ground: Vec<u8>,
}

impl SlotContainer {
    /// Decode a slot file: XOR `0x94` over the whole file, parse the header
    /// and read the stored payload or the raw-copy block stream.
    ///
    /// Every structural mismatch fails by name before any payload is
    /// returned: a header shorter than 13 bytes, a `total_len` that is not
    /// the file length, a decoded length other than `0x44450`, header flag
    /// bits `0x438130` does not read, a block that runs past the container,
    /// and any block not on the raw-copy sub-code. Compressed blocks
    /// (sub-code 1/2 or the `0x20` alternate) and auxiliary-buffer blocks are
    /// native forms whose bodies are not ported; they fail with the block
    /// index and the form instead of decoding garbage.
    pub fn decode(file: &[u8]) -> Result<Self> {
        let plain: Vec<u8> = file.iter().map(|byte| byte ^ SLOT_XOR_KEY).collect();
        let (header, ground) = decode_plain(&plain, Some(GROUND_BLOCK_LEN), "save slot container")?;
        Ok(Self { header, ground })
    }

    /// Encode a ground block the way `0x408d89` writes a slot: the 13-byte
    /// header, then `0x400`-byte blocks on the raw-copy fallback, then the
    /// bytewise XOR `0x94`.
    ///
    /// The native encoder (`0x434b40`) would attempt the two LZ sub-codes per
    /// block and keep one only when it is shorter; those bodies are not
    /// ported, so every block stays on sub-code 0, which the native decoder
    /// accepts as a plain copy (`0x438408`). The payload must be exactly
    /// [`GROUND_BLOCK_LEN`]: a slot holds the ground block and nothing else.
    pub fn encode(ground: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            ground.len() == GROUND_BLOCK_LEN,
            "a save slot carries one 0x44450-byte ground block, not {} bytes",
            ground.len()
        );
        Ok(encode_plain(ground)?.into_iter().map(|byte| byte ^ SLOT_XOR_KEY).collect())
    }

    pub fn header(&self) -> &SlotHeader {
        &self.header
    }

    /// The decoded ground block (`0x44450` bytes).
    pub fn ground(&self) -> &[u8] {
        &self.ground
    }
}

/// The raw-copy container `dragon.dat` and the container `dragon.red` wraps.
///
/// Same 13-byte header and block stream as a slot (`0x438130`), with three
/// native differences:
///
/// * no `0x94` XOR: `dragon.dat` starts `9c330000` and `dragon.red` starts with
///   the plaintext `ARead8\0\0` magic;
/// * the decoded length is the payload's own length, not `0x44450`;
/// * `dragon.red` adds [`RED_PREFIX_LEN`] bytes before the container.
///
/// [`RecordContainer::decode`] accepts the stored form and raw-copy blocks;
/// every compressed sub-code is still unported ([`SlotContainer::decode`] has
/// the same rule), so the retail files above fail by name at the block, not by
/// yielding garbage. [`RecordContainer::encode`] writes the raw-copy form the
/// native decoder accepts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordContainer {
    header: SlotHeader,
    payload: Vec<u8>,
}

impl RecordContainer {
    /// Decode one container: header, then the stored payload or the raw-copy
    /// block stream. Structural mismatches fail by name before any payload is
    /// returned.
    pub fn decode(file: &[u8]) -> Result<Self> {
        let (header, payload) = decode_plain(file, None, "native record container")?;
        Ok(Self { header, payload })
    }

    /// Encode a payload as the raw-copy block stream (`0x400`-byte blocks,
    /// sub-code 0), which `0x438408` accepts as a plain copy.
    pub fn encode(payload: &[u8]) -> Result<Vec<u8>> {
        encode_plain(payload)
    }

    /// Container for one freshly produced payload: the header declares the
    /// payload length and the block stream is the raw-copy form.
    pub fn from_payload(payload: Vec<u8>) -> Result<Self> {
        let file = encode_plain(&payload)?;
        Self::decode(&file)
    }

    pub fn header(&self) -> &SlotHeader {
        &self.header
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// `dragon.sav\dragon.red`: the magic, two opaque header words and one
/// [`RecordContainer`].
///
/// The retail copy carries `220` and `200` in the header words; their meaning
/// is not established, so they are preserved verbatim and never interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedSave {
    /// The two u32 words between [`RED_MAGIC`] and the container.
    pub header: [u32; 2],
    records: RecordContainer,
}

impl RedSave {
    /// Bundle two header words with a record container.
    pub fn new(header: [u32; 2], records: RecordContainer) -> Self {
        Self { header, records }
    }

    /// Decode `dragon.red`, checking the `ARead8` version marker first.
    pub fn decode(file: &[u8]) -> Result<Self> {
        ensure!(
            file.len() >= RED_PREFIX_LEN,
            "dragon.red is {} bytes; the 16-byte ARead8 header is missing",
            file.len()
        );
        ensure!(
            file.get(..RED_MAGIC.len()) == Some(RED_MAGIC.as_slice()),
            "dragon.red magic is {:x?}, not ARead8",
            &file[..RED_MAGIC.len()]
        );
        let header = [le_u32(file, 8)?, le_u32(file, 0xc)?];
        let records = RecordContainer::decode(&file[RED_PREFIX_LEN..])
            .context("dragon.red record container")?;
        Ok(Self { header, records })
    }

    /// Encode the magic, the preserved header words and the container.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = RED_MAGIC.to_vec();
        out.extend_from_slice(&self.header[0].to_le_bytes());
        out.extend_from_slice(&self.header[1].to_le_bytes());
        out.extend_from_slice(&RecordContainer::encode(self.records.payload())?);
        Ok(out)
    }

    pub fn records(&self) -> &RecordContainer {
        &self.records
    }

    pub fn into_records(self) -> RecordContainer {
        self.records
    }
}

/// The two non-slot native session files, imported and exported together.
///
/// IO policy: every artifact commits through
/// [`ClientStorage::write_atomic`](crysirror_core::service::ClientStorage::write_atomic)
/// (host-side temp plus rename), so an interrupted write leaves the previous
/// file intact. The pair is not atomic as a whole; `dragon.red` is written
/// first and `dragon.dat` last, and each file decodes independently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSave {
    pub dat: RecordContainer,
    pub red: RedSave,
}

impl SessionSave {
    /// Decode both files; either failure rejects the pair.
    pub fn decode(dat: &[u8], red: &[u8]) -> Result<Self> {
        Ok(Self {
            dat: RecordContainer::decode(dat).context("dragon.dat")?,
            red: RedSave::decode(red).context("dragon.red")?,
        })
    }

    pub fn encode_dat(&self) -> Result<Vec<u8>> {
        RecordContainer::encode(self.dat.payload()).context("dragon.dat encode")
    }

    pub fn encode_red(&self) -> Result<Vec<u8>> {
        self.red.encode().context("dragon.red encode")
    }

    /// Read both files: the client save namespace first, the read-only mount
    /// as fallback for a fresh copy.
    pub fn read(
        storage: Option<&dyn ClientStorage>,
        mount: &crate::archive::Mount,
    ) -> Result<Self> {
        let read = |path: &VfsPath| -> Result<Vec<u8>> {
            if let Some(bytes) = storage.and_then(|storage| storage.read(path).ok()) {
                return Ok(bytes);
            }
            mount.read(path.relative()).with_context(|| {
                format!(
                    "{} is in neither the save namespace nor the read-only mount",
                    path.relative()
                )
            })
        };
        let dat = read(&dat_path()?)?;
        let red = read(&red_path()?)?;
        Self::decode(&dat, &red)
    }

    /// Export both files atomically per artifact (`dragon.red` first).
    pub fn write(&self, storage: &dyn ClientStorage) -> Result<()> {
        // The native writes into `dragon.sav`; an existing directory is fine.
        let _ = storage.create_directory(&slot_directory()?);
        let red = self.encode_red()?;
        storage
            .write_atomic(&red_path()?, &red)
            .context("dragon.red atomic write")?;
        let dat = self.encode_dat()?;
        storage
            .write_atomic(&dat_path()?, &dat)
            .context("dragon.dat atomic write")?;
        Ok(())
    }

    /// Decode what [`SessionSave::encode_dat`]/[`SessionSave::encode_red`]
    /// produced and prove it is the same bundle.
    pub fn round_trip(&self) -> Result<Self> {
        Self::decode(&self.encode_dat()?, &self.encode_red()?)
    }
}

/// Read one slot (`0x408f3f`): the save namespace first, the read-only mount as
/// fallback, then the container's ground block.
pub fn read_slot(
    storage: Option<&dyn ClientStorage>,
    mount: &crate::archive::Mount,
    index: usize,
) -> Result<Vec<u8>> {
    let path = slot_path(index)?;
    let file = match storage.and_then(|storage| storage.read(&path).ok()) {
        Some(bytes) => bytes,
        None => mount.read(path.relative()).with_context(|| {
            format!(
                "0x408f3f: slot {index} ({}) is in neither the save namespace nor the \
                 read-only mount",
                path.relative()
            )
        })?,
    };
    let slot = SlotContainer::decode(&file).with_context(|| format!("0x408f3f: slot {index}"))?;
    Ok(slot.ground().to_vec())
}

/// Write one slot (`0x408d60`): encode the container and commit it atomically.
pub fn write_slot(storage: &dyn ClientStorage, index: usize, ground: &[u8]) -> Result<VfsPath> {
    let file = SlotContainer::encode(ground).context("0x408d60: encode the slot container")?;
    // The native writes into `dragon.sav`; an existing directory is fine.
    let _ = storage.create_directory(&slot_directory()?);
    let path = slot_path(index)?;
    storage
        .write_atomic(&path, &file)
        .with_context(|| format!("0x408d60: write slot {index} ({})", path.relative()))?;
    Ok(path)
}

/// Parse the 13-byte header and the payload after it.
///
/// `expected` is the slot's exact `0x44450` ground-block length; `None` for the
/// variable-length record containers.
fn decode_plain(
    plain: &[u8],
    expected: Option<usize>,
    noun: &str,
) -> Result<(SlotHeader, Vec<u8>)> {
    ensure!(
        plain.len() >= SLOT_HEADER_LEN,
        "{noun} is {} bytes; the 13-byte header is missing",
        plain.len()
    );
    let header = SlotHeader {
        decoded_len: le_u32(plain, 0)?,
        total_len: le_u32(plain, 4)?,
        block_size: le_u32(plain, 8)?,
        flags: plain[0xc],
    };
    ensure!(
        header.total_len as usize == plain.len(),
        "{noun} declares {} bytes but the file holds {}",
        header.total_len,
        plain.len()
    );
    if let Some(expected) = expected {
        ensure!(
            header.decoded_len as usize == expected,
            "{noun} decodes to {} bytes; the ground block is exactly 0x44450",
            header.decoded_len
        );
    }
    ensure!(
        header.flags & !(SLOT_FLAG_STORED | SLOT_FLAG_AUX) == 0,
        "{noun} flags {:#04x} include bits 0x438130 does not read",
        header.flags
    );
    let payload = &plain[SLOT_HEADER_LEN..];
    let data = if header.flags & SLOT_FLAG_STORED != 0 {
        match expected {
            Some(expected) => ensure!(
                payload.len() == expected,
                "stored {noun} holds {} payload bytes, not the 0x44450 ground block",
                payload.len()
            ),
            None => ensure!(
                payload.len() == header.decoded_len as usize,
                "stored {noun} holds {} payload bytes, not its declared {} bytes",
                payload.len(),
                header.decoded_len
            ),
        }
        payload.to_vec()
    } else {
        read_blocks(payload, noun)?
    };
    match expected {
        Some(expected) => ensure!(
            data.len() == expected,
            "{noun} blocks decode to {} bytes; the ground block is exactly 0x44450",
            data.len()
        ),
        None => ensure!(
            data.len() == header.decoded_len as usize,
            "{noun} blocks decode to {} bytes; the header declares {}",
            data.len(),
            header.decoded_len
        ),
    }
    Ok((header, data))
}

/// Write the 13-byte header and the raw-copy block stream the native encoder
/// starts from: `0x400`-byte blocks, sub-code 0 (`0x43550b` seeds every block
/// with sub-code 0 and replaces it only when a sub-code is shorter; the LZ
/// bodies are unported).
fn encode_plain(payload: &[u8]) -> Result<Vec<u8>> {
    let blocks = payload.len().div_ceil(SLOT_BLOCK_SIZE);
    let total = SLOT_HEADER_LEN + BLOCK_HEADER_LEN * blocks + payload.len();
    ensure!(
        total <= u32::MAX as usize,
        "native record container exceeds u32 length"
    );
    ensure!(
        payload.len() <= u32::MAX as usize,
        "native record container payload exceeds u32 length"
    );
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(SLOT_BLOCK_SIZE as u32).to_le_bytes());
    out.push(0);
    for chunk in payload.chunks(SLOT_BLOCK_SIZE) {
        out.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        out.push(0);
        out.extend_from_slice(chunk);
    }
    Ok(out)
}

/// Walk the block stream: `0x438130` loops until the stream is exhausted, so
/// every block must fit and the headers must consume it exactly.
fn read_blocks(mut rest: &[u8], noun: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(rest.len().min(GROUND_BLOCK_LEN));
    let mut index = 0usize;
    while !rest.is_empty() {
        ensure!(
            rest.len() >= BLOCK_HEADER_LEN,
            "{noun} block {index} header runs past the container end"
        );
        let len = le_u32(rest, 0)? as usize;
        let flags = rest[4];
        let codec = flags & 0x0f;
        ensure!(
            flags & !(0x0f | BLOCK_FLAG_AUX | BLOCK_FLAG_ALT) == 0,
            "{noun} block {index} has unknown flag bits {flags:#04x}"
        );
        ensure!(
            len <= rest.len() - BLOCK_HEADER_LEN,
            "{noun} block {index} declares {len} payload bytes past the container end"
        );
        ensure!(
            flags & BLOCK_FLAG_AUX == 0,
            "{noun} block {index} routes its payload through the auxiliary buffer \
             (flag 0x10, 0x438730 merge); not ported"
        );
        ensure!(
            flags & BLOCK_FLAG_ALT == 0,
            "{noun} block {index} uses the alternate sub-code \
             (flag 0x20, 0x4392b0/0x438f69/0x438adf); not ported"
        );
        ensure!(
            codec == 0,
            "{noun} block {index} uses container sub-code {codec} \
             (0x438d10/0x438990 family); only the raw copy is decoded"
        );
        out.extend_from_slice(&rest[BLOCK_HEADER_LEN..BLOCK_HEADER_LEN + len]);
        rest = &rest[BLOCK_HEADER_LEN + len..];
        index += 1;
    }
    Ok(out)
}

fn le_u32(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .with_context(|| format!("short read at {at:#x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
