//! Read-only game assets stored as a stored zip inside the installing APK.
//!
//! Android installs the APK as a zip the app can read but not mount as a
//! directory. The pipeline packs the staged game into `assets/game.zip` with
//! stored (uncompressed) members; this source exposes that inner tree through
//! the ordinary remote-source capabilities, so detection and the runtime read
//! game bytes in place instead of copying a second tree into app storage.
//!
//! The outer asset entry must be stored too (Gradle `noCompress "zip"`), which
//! keeps member offsets directly addressable. Deflated members are refused
//! with a named error: random access is the reason this source exists.
use crysirror_core::{
    Error, Result, service::AssetReader, vfs::VfsProvider,
};
use crysirror_network::{Metadata, RemoteStorage};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, Mutex},
};

const EOCD: u32 = 0x0605_4b50;
const EOCD64: u32 = 0x0606_4b50;
const EOCD64_LOCATOR: u32 = 0x0706_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;
const STORED: u16 = 0;

struct ZipSource {
    file: Mutex<File>,
    len: u64,
}

impl ZipSource {
    fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        Ok(Self {
            file: Mutex::new(file),
            len,
        })
    }
    fn read_at(&self, offset: u64, count: usize) -> Result<Vec<u8>> {
        let mut out = vec![0; count];
        self.read_exact_at(offset, &mut out)?;
        Ok(out)
    }
    fn read_exact_at(&self, offset: u64, out: &mut [u8]) -> Result<()> {
        let mut file = self.file.lock().map_err(|_| Error::Io("zip reader poisoned".into()))?;
        file.seek(SeekFrom::Start(offset)).map_err(io)?;
        file.read_exact(out).map_err(io)?;
        Ok(())
    }
}

fn io(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        Error::NotFound
    } else {
        Error::Io(error.to_string())
    }
}
fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    bytes
        .get(at..at + 2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .ok_or_else(|| Error::Invalid("zip field out of range"))
}
fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    bytes
        .get(at..at + 4)
        .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
        .ok_or_else(|| Error::Invalid("zip field out of range"))
}
fn u64_at(bytes: &[u8], at: usize) -> Result<u64> {
    bytes
        .get(at..at + 8)
        .map(|v| u64::from_le_bytes(v.try_into().expect("eight bytes")))
        .ok_or_else(|| Error::Invalid("zip field out of range"))
}

struct Directory {
    offset: u64,
    size: u64,
    count: u64,
}

/// Locate the end-of-central-directory records at the end of `[base, base+len)`.
fn directory(source: &ZipSource, base: u64, len: u64) -> Result<Directory> {
    if len < 22 {
        return Err(Error::Invalid("zip archive too short"));
    }
    let tail = len.min(22 + u64::from(u16::MAX) + 20);
    let end = base + len;
    let bytes = source.read_at(end - tail, tail as usize)?;
    let mut found = None;
    for at in (0..=bytes.len().saturating_sub(22)).rev() {
        if u32_at(&bytes, at)? == EOCD {
            let comment = usize::from(u16_at(&bytes, at + 20)?);
            if at + 22 + comment == bytes.len() {
                found = Some(at);
                break;
            }
        }
    }
    let at = found.ok_or_else(|| Error::Invalid("zip end record missing"))?;
    let mut size = u64::from(u32_at(&bytes, at + 12)?);
    let mut offset = u64::from(u32_at(&bytes, at + 16)?);
    let mut count = u64::from(u16_at(&bytes, at + 10)?);
    if size == u64::from(u32::MAX) || offset == u64::from(u32::MAX) || count == 0xFFFF {
        let locator = at
            .checked_sub(20)
            .ok_or_else(|| Error::Invalid("zip64 locator missing"))?;
        if u32_at(&bytes, locator)? != EOCD64_LOCATOR {
            return Err(Error::Invalid("zip64 locator missing"));
        }
        let record = u64_at(&bytes, locator + 8)?;
        let header = source.read_at(base + record, 56)?;
        if u32_at(&header, 0)? != EOCD64 {
            return Err(Error::Invalid("zip64 end record missing"));
        }
        count = u64_at(&header, 32)?;
        size = u64_at(&header, 40)?;
        offset = u64_at(&header, 48)?;
    }
    Ok(Directory { offset, size, count })
}

struct CentralEntry {
    name: String,
    method: u16,
    compressed: u64,
    size: u64,
    local: u64,
}

fn zip64_extra(extra: &[u8], compressed: u64, size: u64, local: u64) -> Result<(u64, u64, u64)> {
    let mut at = 0;
    while at + 4 <= extra.len() {
        let tag = u16_at(extra, at)?;
        let len = usize::from(u16_at(extra, at + 2)?);
        let body = extra
            .get(at + 4..at + 4 + len)
            .ok_or_else(|| Error::Invalid("zip extra field out of range"))?;
        if tag == 0x0001 {
            let mut cursor = 0;
            let mut take = |value: u64| -> Result<u64> {
                if value != u64::from(u32::MAX) {
                    return Ok(value);
                }
                let next = u64_at(body, cursor)?;
                cursor += 8;
                Ok(next)
            };
            let size = take(size)?;
            let compressed = take(compressed)?;
            let local = take(local)?;
            return Ok((compressed, size, local));
        }
        at += 4 + len;
    }
    Ok((compressed, size, local))
}

fn central_directory(source: &ZipSource, base: u64, dir: &Directory) -> Result<Vec<CentralEntry>> {
    if dir.size == 0 || dir.count == 0 {
        return Ok(Vec::new());
    }
    let bytes = source.read_at(base + dir.offset, usize::try_from(dir.size).map_err(|_| Error::Limit("zip directory size"))?)?;
    let mut entries = Vec::new();
    let mut at = 0usize;
    for _ in 0..dir.count {
        if u32_at(&bytes, at)? != CENTRAL {
            return Err(Error::Invalid("zip central directory signature"));
        }
        let method = u16_at(&bytes, at + 10)?;
        let compressed = u64::from(u32_at(&bytes, at + 20)?);
        let size = u64::from(u32_at(&bytes, at + 24)?);
        let name_len = usize::from(u16_at(&bytes, at + 28)?);
        let extra_len = usize::from(u16_at(&bytes, at + 30)?);
        let comment_len = usize::from(u16_at(&bytes, at + 32)?);
        let local = u64::from(u32_at(&bytes, at + 42)?);
        let name = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| Error::Invalid("zip name out of range"))?;
        let extra = bytes
            .get(at + 46 + name_len..at + 46 + name_len + extra_len)
            .ok_or_else(|| Error::Invalid("zip extra out of range"))?;
        let (compressed, size, local) = zip64_extra(extra, compressed, size, local)?;
        let name = String::from_utf8_lossy(name).replace('\\', "/");
        entries.push(CentralEntry {
            name,
            method,
            compressed,
            size,
            local,
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

fn data_offset(source: &ZipSource, base: u64, entry: &CentralEntry) -> Result<u64> {
    let header = source.read_at(base + entry.local, 30)?;
    if u32_at(&header, 0)? != LOCAL {
        return Err(Error::Invalid("zip local header signature"));
    }
    let name = u64::from(u16_at(&header, 26)?);
    let extra = u64::from(u16_at(&header, 28)?);
    Ok(base + entry.local + 30 + name + extra)
}

/// The installing APK's stored asset archive, exposed as a read-only tree.
pub struct ApkStorage {
    apk: String,
    source: ZipSource,
    archive: String,
    files: BTreeMap<String, (u64, u64)>,
    dirs: BTreeSet<String>,
    /// ASCII case-folded lookup; `None` marks two spellings that would alias.
    folded: BTreeMap<String, Option<String>>,
}

impl ApkStorage {
    /// `entry` names the outer APK asset holding the stored game zip.
    pub fn open(apk: &Path, entry: &str) -> Result<Self> {
        let source = ZipSource::open(apk)?;
        let outer = directory(&source, 0, source.len)?;
        let target = central_directory(&source, 0, &outer)?
            .into_iter()
            .find(|e| e.name == entry)
            .ok_or_else(|| Error::Invalid("APK game archive missing"))?;
        if target.method != STORED {
            return Err(Error::Invalid(
                "APK game archive must be stored (noCompress \"zip\")",
            ));
        }
        let base = data_offset(&source, 0, &target)?;
        if base.checked_add(target.size).is_none_or(|end| end > source.len) {
            return Err(Error::Invalid("APK game archive range"));
        }
        let inner = directory(&source, base, target.size)?;
        let mut files = BTreeMap::new();
        let mut dirs = BTreeSet::new();
        for entry in central_directory(&source, base, &inner)? {
            if entry.name.ends_with('/') {
                continue;
            }
            if entry.method != STORED {
                return Err(Error::Invalid(
                    "game archive member must be stored for random access",
                ));
            }
            if entry.compressed != entry.size {
                return Err(Error::Invalid("stored game archive member size"));
            }
            let offset = data_offset(&source, base, &entry)?;
            if offset.checked_add(entry.size).is_none_or(|end| end > source.len) {
                return Err(Error::Invalid("game archive member range"));
            }
            let mut parent = entry.name.rsplit_once('/').map(|(dir, _)| dir.to_owned());
            while let Some(dir) = parent {
                dirs.insert(dir.clone());
                parent = dir.rsplit_once('/').map(|(dir, _)| dir.to_owned());
            }
            files.insert(entry.name, (offset, entry.size));
        }
        let mut folded: BTreeMap<String, Option<String>> = BTreeMap::new();
        for name in files.keys().chain(dirs.iter()) {
            match folded.entry(name.to_ascii_lowercase()) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(Some(name.clone()));
                }
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    if slot.get().as_deref() != Some(name.as_str()) {
                        slot.insert(None);
                    }
                }
            }
        }
        Ok(Self {
            apk: apk.to_string_lossy().into_owned(),
            source,
            archive: entry.to_owned(),
            files,
            dirs,
            folded,
        })
    }
    fn resolve(&self, relative: &str) -> Result<String> {
        if relative.is_empty() {
            return Ok(String::new());
        }
        if self.files.contains_key(relative) || self.dirs.contains(relative) {
            return Ok(relative.to_owned());
        }
        self.folded
            .get(&relative.to_ascii_lowercase())
            .and_then(Clone::clone)
            .ok_or(Error::NotFound)
    }
    fn kind_of(&self, relative: &str) -> Result<bool> {
        let name = self.resolve(relative)?;
        if self.dirs.contains(&name) {
            return Ok(true);
        }
        if self.files.contains_key(&name) {
            return Ok(false);
        }
        if name.is_empty() {
            return Ok(true);
        }
        Err(Error::NotFound)
    }
}

impl RemoteStorage for ApkStorage {
    fn metadata(&self, relative: &str) -> Result<Metadata> {
        let directory = self.kind_of(relative)?;
        let relative = self.resolve(relative)?;
        let len = if directory {
            0
        } else {
            self.files.get(&relative).map(|(_, len)| *len).unwrap_or(0)
        };
        Ok(Metadata {
            directory,
            len,
        })
    }
    fn origin(&self) -> &str {
        &self.apk
    }
}

impl VfsProvider for ApkStorage {
    fn kind(&self) -> &'static str {
        "apk-asset-archive"
    }
    fn container_source(&self) -> Option<&str> {
        Some(&self.archive)
    }
    fn read(&self, relative: &str) -> Result<Vec<u8>> {
        let reader = self.open(relative)?;
        let len = usize::try_from(reader.len()?).map_err(|_| Error::Limit("apk asset size"))?;
        if len as u64 > crysirror_core::limits::LARGE_ASSET_BYTES {
            return Err(Error::Limit("apk asset size"));
        }
        let mut bytes = vec![0; len];
        let mut done = 0;
        while done < len {
            let count = reader.read_at(done as u64, &mut bytes[done..])?;
            if count == 0 {
                return Err(Error::Invalid("apk asset short read"));
            }
            done += count;
        }
        Ok(bytes)
    }
    fn open(&self, relative: &str) -> Result<Arc<dyn AssetReader>> {
        let name = self.resolve(relative)?;
        let (offset, len) = self.files.get(&name).copied().ok_or(Error::NotFound)?;
        Ok(Arc::new(ZipAssetReader {
            source: Arc::new(ZipHandle {
                file: Mutex::new(
                    self.source
                        .file
                        .lock()
                        .map_err(|_| Error::Io("zip reader poisoned".into()))?
                        .try_clone()
                        .map_err(io)?,
                ),
            }),
            offset,
            len,
        }))
    }
    fn exists(&self, relative: &str) -> bool {
        self.resolve(relative).is_ok()
    }
    fn list_dir(&self, dir: &str) -> Result<Vec<String>> {
        let dir = self.resolve(dir)?;
        if !dir.is_empty() && !self.dirs.contains(&dir) {
            return Err(Error::NotFound);
        }
        let mut names = BTreeSet::new();
        for name in self.files.keys() {
            let (parent, child) = name.rsplit_once('/').unwrap_or(("", name.as_str()));
            if parent == dir {
                names.insert(child.to_owned());
            }
        }
        for name in &self.dirs {
            let (parent, child) = name.rsplit_once('/').unwrap_or(("", name.as_str()));
            if parent == dir {
                names.insert(child.to_owned());
            }
        }
        Ok(names.into_iter().collect())
    }
    fn list(&self) -> Result<Vec<String>> {
        Ok(self.files.keys().cloned().collect())
    }
}

struct ZipHandle {
    file: Mutex<File>,
}

struct ZipAssetReader {
    source: Arc<ZipHandle>,
    offset: u64,
    len: u64,
}

impl AssetReader for ZipAssetReader {
    fn len(&self) -> Result<u64> {
        Ok(self.len)
    }
    fn read_at(&self, offset: u64, out: &mut [u8]) -> Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let count = out.len().min(usize::try_from(self.len - offset).unwrap_or(usize::MAX));
        let mut file = self
            .source
            .file
            .lock()
            .map_err(|_| Error::Io("zip member reader poisoned".into()))?;
        file.seek(SeekFrom::Start(self.offset + offset)).map_err(io)?;
        file.read_exact(&mut out[..count]).map_err(io)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let offset = out.len() as u32;
            out.extend_from_slice(&LOCAL.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&STORED.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            central.extend_from_slice(&CENTRAL.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&STORED.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn fixture() -> std::path::PathBuf {
        let inner = stored_zip(&[
            ("script/start.s", b"hello"),
            ("GameData/data1.pack", &[7u8; 4096]),
        ]);
        let outer = stored_zip(&[("assets/game.zip", &inner)]);
        let path = std::env::temp_dir().join(format!(
            "crysirror-apk-storage-{}-{}.apk",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let mut file = File::create(&path).unwrap();
        file.write_all(&outer).unwrap();
        path
    }

    #[test]
    fn apk_assets_read_without_extraction() {
        let path = fixture();
        let storage = ApkStorage::open(&path, "assets/game.zip").unwrap();
        assert_eq!(storage.read("script/start.s").unwrap(), b"hello");
        assert_eq!(storage.read("gamedata/DATA1.PACK").unwrap(), vec![7u8; 4096]);
        assert_eq!(
            storage.list_dir("").unwrap(),
            vec!["GameData".to_string(), "script".to_string()]
        );
        assert!(storage.metadata("script").unwrap().directory);
        let reader = storage.open("GameData/data1.pack").unwrap();
        assert_eq!(reader.len().unwrap(), 4096);
        let mut bytes = [0u8; 16];
        assert_eq!(reader.read_at(4090, &mut bytes).unwrap(), 6);
        assert_eq!(&bytes[..6], &[7u8; 6]);
        let _ = std::fs::remove_file(path);
    }
}
