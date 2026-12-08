// SPDX-License-Identifier: MPL-2.0
//! The project map list: project `+0xA0`, class `0x190`.
//!
//! `SceneController.newGame` (`0x438F80` → `0x416530`) pushes the start map id
//! from project `+0x374` and `ecx = session+0x250` into `0x418A50`, which looks
//! the id up in this list (`0x45A730`), builds the `0x320`-byte map object
//! (`0x47F270`) and installs it (`0x418E00`); the stack then resets with top
//! `3` and `0x46EF50(3, -1)` enters `SceneType.BATTLESETUP`.
//!
//! # Where the list starts
//!
//! The project loader `0x45CCC0` takes its stream from the data section's own
//! hand-off: `[reader+0x40]` is the file base and `[reader+0x60] + 0xA8` the
//! cursor (`0x45CD04..0x45CD37`). `0x45C6F0` copies the container's `0xA8`-byte
//! header to `reader+0x4C` (`0x45C84C..0x45C856`), so `reader+0x60` is header
//! word `+0x14`; on this copy that word plus `0xA8` is the first byte of the
//! plaintext section. **The project block therefore starts at the section
//! start**, not after a class-list run:
//!
//! 1. `0x45CE2E..0x45CE34`: 16 bytes → `project+0x00`.
//! 2. `0x45CE3D..0x45CE49`: one leading word; `0xFF` selects one more skipped
//!    word (`0x45CE4C..0x45CE57`).
//! 3. `0x45CE5A`: `0x494CE0(project+0xA0, reader)`, whose first call is
//!    `0x48F120(0x190, project+0xA0)` (`0x494CF8`) — the map list.
//!
//! Steps 1 and 2 are exactly [`crate::event::DataSection`]'s key-material copy
//! and leading word, so the map list's count sits at `DataSection::cursor()`
//! (`0x14` here, leading word `238`). The other project cells follow it
//! (`+0xA4`..`+0xB0`, then `+0x130`, the base-data lists at `+0x1F8`, the UI
//! tables), and the six window texts the project-config leaf scans for sit at
//! `+0x2D8` of the same block — which is why that leaf could address the block
//! by grammar while the map list, at its start, was not read.
//!
//! # The record
//!
//! `0x48F120` reads the count, then per record one `u32` index into the
//! record's `+8` and the class's `load` (vtable slot 2). The class-`0x190`
//! record is the `0x320`-byte object of factory case `0x48D7D7` (vtable
//! `0x4E1350`, ctor `0x47F270`), and `0x47FA80` reads, in order: width
//! `+0x20`, height `+0x24`, a region count `+0x28` with `count*8` bytes into
//! `+0x30`, `+0x2C`, `+0x1E0`, `+0x1C0`, `+0x1C4` (the last one's advance is
//! the `0x47FB21..0x47FB2A` block), `+0x1C8` (tag `>= 0x406`, else `1`),
//! `+0x1CC`/`+0x1D0` (tag `>= 0x43D`, else `0`/`-1`), `+0x1D8`/`+0x1DC`,
//! `0x38` bytes into `+0x1E8`, then `width*height*4` bytes twice (the cell
//! arrays at `+0x220`/`+0x224`), two texts `+0x28C`/`+0x290`, the words
//! `+0x10`/`+0x14`, the name `+0x18`, the description `+0x1C`, and six
//! sub-lists `0x196`/`0x196`/`0xCE`/`0`/`0`/`0` (the last gated at tag
//! `>= 0x3EE`) into `+0x280`/`+0x284`/`+0x260`/`+0x228`/`+0x230`/`+0x294`.
//!
//! Tag `0x524` (this copy) passes every gate. The editor-only copy branch
//! (`[0x510554]`, and tag `< 0x404` through `0x47DA60`) is not reached by a
//! player run and is refused by name.
//!
//! # Sub-list grammars
//!
//! | Class | Loader | Record |
//! | --- | --- | --- |
//! | `0x196` | `0x47DD70` (vtable `0x4E1620` slot 2) | one text |
//! | `0xCE` | `0x482690` (vtable `0x4E2338` slot 2) | two words, two texts, one word |
//! | `0` | `0x475940` (vtable `0x4E1800` slot 2) | not decoded |
//!
//! # What the walk still needs
//!
//! The three class-`0` sub-lists hold the map's own placement records: the
//! `0x475940` loader reads a `0x50`-byte block, `0x28` and `8`-byte skips, the
//! `0x429`/`0x46B` gated words, two texts, then its own lists (`0x9C6`,
//! `0x1F4`, `0x194`, `0x2710`, `0xD3`, `0x9CC`). Until that grammar is decoded
//! the walk stops at the first record with a non-empty class-`0` list, which is
//! the retail list's **first** record. [`MapList::records`] therefore reports
//! the records the walk actually finished, [`MapList::stop`] names the
//! obstacle, and the count alone is measured.

use anyhow::{Context, Result, bail};

use crate::event::DataSection;

/// Debt id: the class-`0` placement records the map walk reaches first.
pub const SATD_MAP_LIST: &str = "SATD-srpgstudio-map-list";

/// The class of the map list (`0x494CF8`).
pub const MAP_CLASS: u32 = 0x190;
/// The class of the two one-text sub-lists (`0x47FD05..0x47FD24`).
pub const MAP_EVENT_CLASS: u32 = 0x196;
/// The class of the point sub-list (`0x47FD29..0x47FD36`).
pub const MAP_PLACE_CLASS: u32 = 0xCE;
/// The class of the three placement sub-lists (`0x47FD3B..0x47FD74`).
pub const MAP_OBJECT_CLASS: u32 = 0;
/// `+0x1C8` is read from this container tag on (`0x47FB40`).
pub const MAP_FLAG_TAG: u32 = 0x406;
/// `+0x1CC`/`+0x1D0` are read from this tag on (`0x47FB77`).
pub const MAP_PAIR_TAG: u32 = 0x43D;
/// The sixth sub-list exists from this tag on (`0x47FD62`).
pub const MAP_SIXTH_TAG: u32 = 0x3EE;
/// Below this tag the loader reads the editor block through `0x47DA60`.
pub const MAP_EDITOR_TAG: u32 = 0x404;

/// Upper bound on one list count, so a corrupt count fails by name.
const MAX_RECORDS: u32 = 1 << 16;
/// Upper bound on one text (`0x48EFD0` reads a byte length and copies it).
const MAX_TEXT_BYTES: u32 = 1 << 16;
/// The region block is `count*8` bytes copied into a `0x38`-byte field
/// (`lea ebx+0x30` then `0x49F770`); a larger count would overflow it.
const MAX_REGIONS: u32 = (0x38 / 8) as u32;
/// Upper bound on one map's cell count, so a corrupt width/height fails
/// before the byte count can wrap.
const MAX_CELLS: u32 = 1 << 24;
/// The loader's fixed `0x38`-byte transform block (`0x47FBD9..0x47FC06`).
const TRANSFORM_BYTES: usize = 0x38;

/// The six sub-list classes, in loader order.
const SUB_LIST_CLASSES: [u32; 6] = [
    MAP_EVENT_CLASS,
    MAP_EVENT_CLASS,
    MAP_PLACE_CLASS,
    MAP_OBJECT_CLASS,
    MAP_OBJECT_CLASS,
    MAP_OBJECT_CLASS,
];

/// One decoded map record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapRecord {
    /// The list index the loader stores at `+8` (`0x48F191`).
    pub index: u32,
    /// `+0x20`.
    pub width: u32,
    /// `+0x24`.
    pub height: u32,
    /// `+0x28`: the count of the `+0x30` region pairs.
    pub regions: u32,
    /// `+0x18`, read after the two `+0x10`/`+0x14` words.
    pub name: String,
    /// `+0x1C`.
    pub description: String,
    /// The six sub-list counts, in loader order.
    pub sub_lists: [u32; 6],
}

/// One decoded map list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapList {
    /// Offset of the declared count (`DataSection::cursor()`).
    pub at: usize,
    /// The declared record count.
    pub count: u32,
    /// The records whose header *and* six sub-lists the walk finished.
    pub records: Vec<MapRecord>,
    /// Why the walk stopped before [`Self::count`], when it did.
    pub stop: Option<String>,
}

impl MapList {
    /// Whether the walk reached every declared record.
    pub fn complete(&self) -> bool {
        self.stop.is_none() && self.records.len() == self.count as usize
    }
}

/// Decode the map list at the section's hand-off cursor.
///
/// The count is always reported; the walk keeps only the records it finished
/// and names why it stopped, so a caller never answers records it did not
/// measure.
pub fn decode(section: &DataSection, tag: u32) -> Result<MapList> {
    let bytes = section.bytes();
    let at = section.cursor();
    let count = word(bytes, at, "map list count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio map: the list at {at:#x} declares {count} records (limit {MAX_RECORDS})"
        );
    }
    let mut cursor = at + 4;
    let mut records = Vec::new();
    let mut stop = None;
    for ordinal in 0..count {
        let (record, after_fields) = record(bytes, cursor, tag)?;
        match sub_lists(bytes, after_fields) {
            Ok(end) => {
                records.push(record);
                cursor = end;
            }
            Err(reason) => {
                stop = Some(format!(
                    "map record {} of {count} at {cursor:#x} (index {}): {reason}",
                    ordinal + 1,
                    record.index
                ));
                break;
            }
        }
    }
    Ok(MapList {
        at,
        count,
        records,
        stop,
    })
}

/// Decode one map record's own fields (`0x47FA80` up to the sub-lists).
fn record(bytes: &[u8], at: usize, tag: u32) -> Result<(MapRecord, usize)> {
    let index = word(bytes, at, "record index")?;
    let mut cursor = at + 4;
    let width = word(bytes, cursor, "map width")?;
    let height = word(bytes, cursor + 4, "map height")?;
    let regions = word(bytes, cursor + 8, "map region count")?;
    cursor += 12;
    if width == 0 || height == 0 {
        bail!("srpgstudio map: record {index} declares a {width}x{height} map");
    }
    if regions > MAX_REGIONS {
        bail!(
            "srpgstudio map: record {index} declares {regions} region pairs; the loader copies \
             count*8 bytes into a {TRANSFORM_BYTES:#x}-byte field, so at most {MAX_REGIONS} fit"
        );
    }
    cursor += regions as usize * 8;
    let cells = width
        .checked_mul(height)
        .filter(|cells| *cells <= MAX_CELLS)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "srpgstudio map: record {index} declares {width}x{height} cells (limit {MAX_CELLS})"
            )
        })?;
    // `+0x2C`, `+0x1E0`, `+0x1C0`, `+0x1C4`; the last one's advance is the
    // `0x47FB21..0x47FB2A` block, so the run is exactly 16 bytes.
    cursor += 16;
    if tag < MAP_EDITOR_TAG {
        bail!(
            "srpgstudio map: record {index} is read at container tag {tag:#x}; below \
             {MAP_EDITOR_TAG:#x} the loader reads the editor block through 0x47DA60, which this \
             port does not model ({SATD_MAP_LIST})"
        );
    }
    if tag >= MAP_FLAG_TAG {
        cursor += 4;
    }
    if tag >= MAP_PAIR_TAG {
        cursor += 8;
    }
    cursor += 8;
    cursor += TRANSFORM_BYTES;
    // The two `width*height*4` cell arrays (`0x47FC32..0x47FCBE`).
    let array = cells as usize * 4;
    cursor = cursor
        .checked_add(array * 2)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "srpgstudio map: record {index} needs {array} bytes per cell array from \
                 {cursor:#x}, past the {}-byte section",
                bytes.len()
            )
        })?;
    let _left = text(bytes, &mut cursor, "map text +0x28C")?;
    let _right = text(bytes, &mut cursor, "map text +0x290")?;
    // `+0x10`/`+0x14`.
    let _kind = word(bytes, cursor, "map word +0x10")?;
    let _style = word(bytes, cursor + 4, "map word +0x14")?;
    cursor += 8;
    let name = text(bytes, &mut cursor, "map name")?;
    let description = text(bytes, &mut cursor, "map description")?;
    if tag < MAP_SIXTH_TAG {
        bail!(
            "srpgstudio map: record {index} is read at container tag {tag:#x}; below \
             {MAP_SIXTH_TAG:#x} the sixth sub-list is not in the stream ({SATD_MAP_LIST})"
        );
    }
    Ok((
        MapRecord {
            index,
            width,
            height,
            regions,
            name: name.trim_end_matches('\0').to_string(),
            description: description.trim_end_matches('\0').to_string(),
            sub_lists: [0; 6],
        },
        cursor,
    ))
}

/// Walk the six sub-lists at `at`, or name the record class that blocks them.
///
/// Each sub-list is one `0x48F120` call (`0x47FD05..0x47FD74`), so the stream
/// carries **each list's count followed by that list's records**, not six
/// counts up front.
fn sub_lists(bytes: &[u8], at: usize) -> std::result::Result<usize, String> {
    let mut cursor = at;
    for (slot, class) in SUB_LIST_CLASSES.iter().copied().enumerate() {
        let count = word(bytes, cursor, "map sub-list count")
            .map_err(|error| format!("the record's sub-list {} count: {error}", slot + 1))?;
        cursor += 4;
        if count > MAX_RECORDS {
            return Err(format!(
                "the class-{class:#x} sub-list declares {count} records (limit {MAX_RECORDS})"
            ));
        }
        if count == 0 {
            continue;
        }
        match class {
            MAP_EVENT_CLASS => {
                // `0x47DD70`: the list index, then one text per record.
                for _ in 0..count {
                    cursor += 4;
                    text(bytes, &mut cursor, "map event text").map_err(|error| error.to_string())?;
                }
            }
            MAP_PLACE_CLASS => {
                // `0x482690`, after the shared index: two words, two texts and
                // one word per record.
                for _ in 0..count {
                    cursor += 12;
                    text(bytes, &mut cursor, "map place text +0x18")
                        .map_err(|error| error.to_string())?;
                    text(bytes, &mut cursor, "map place text +0x1C")
                        .map_err(|error| error.to_string())?;
                    cursor += 4;
                }
            }
            _ => {
                return Err(format!(
                    "the class-{class:#x} placement sub-list carries {count} record(s) at \
                     {cursor:#x}; 0x475940 reads a 0x50-byte block, two texts and then its own \
                     0x9C6/0x1F4/0x194/0x2710/0xD3/0x9CC lists per record and that grammar is not \
                     decoded ({SATD_MAP_LIST})"
                ));
            }
        }
    }
    // `0x47FEDC` continues the record after the sixth list: the class-`0` lists
    // at `+0x22C`/`+0x234`/`+0x298`, six class-`0x1F4` lists, then `0x192`,
    // `0x197`, a variable-class call and the `0x4FD`-gated run. Until that tail
    // is decoded a record cannot be counted as walked.
    Err(format!(
        "the record's list tail after its sixth list is not decoded (0x47FEDC: class-0 lists at \
         +0x22C/+0x234/+0x298, six 0x1F4 lists, 0x192, 0x197, a variable-class call and the \
         0x4FD-gated run; the six lists ended at {cursor:#x}) ({SATD_MAP_LIST})"
    ))
}

/// The `u32` at `at`, or a named error carrying the offset.
fn word(bytes: &[u8], at: usize, what: &str) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .with_context(|| format!("srpgstudio map: the section ends before {what} at {at:#x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// One text: `u32` byte length, then that many UTF-16LE bytes (`0x48EFD0`).
fn text(bytes: &[u8], cursor: &mut usize, what: &str) -> Result<String> {
    let length = word(bytes, *cursor, what)?;
    if length > MAX_TEXT_BYTES {
        bail!(
            "srpgstudio map: {what} at {:#x} declares {length} bytes (limit {MAX_TEXT_BYTES})",
            *cursor
        );
    }
    if length % 2 != 0 {
        bail!(
            "srpgstudio map: {what} at {:#x} declares an odd byte length {length}",
            *cursor
        );
    }
    let start = *cursor + 4;
    let end = start
        .checked_add(length as usize)
        .filter(|end| *end <= bytes.len())
        .with_context(|| {
            format!(
                "srpgstudio map: {what} at {:#x} declares {length} bytes, past the {}-byte section",
                *cursor,
                bytes.len()
            )
        })?;
    let slice = &bytes[start..end];
    let mut units = Vec::with_capacity(slice.len() / 2);
    for pair in slice.chunks_exact(2) {
        units.push(u16::from_le_bytes([pair[0], pair[1]]));
    }
    *cursor = end;
    Ok(String::from_utf16_lossy(&units))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::KEY_LEN;

    const MATERIAL: [u8; KEY_LEN] = [0x5A; KEY_LEN];

    /// A section whose hand-off cursor (`0x14`) carries `body`.
    fn section(body: &[u8]) -> DataSection {
        let mut bytes = MATERIAL.to_vec();
        bytes.extend_from_slice(&0xEEu32.to_le_bytes());
        bytes.extend_from_slice(body);
        DataSection::open(bytes, &MATERIAL).expect("the fixture key copy matches")
    }

    fn push_text(body: &mut Vec<u8>, text: &str) {
        // The length is the byte count of the UTF-16LE body (`0x48EFD0`), not
        // the UTF-8 length of the literal.
        let units: Vec<u16> = text.encode_utf16().collect();
        body.extend_from_slice(&((units.len() * 2) as u32).to_le_bytes());
        for unit in units {
            body.extend_from_slice(&unit.to_le_bytes());
        }
    }

    /// A one-record list with a `2x3` map and the given sub-list counts. The
    /// records of the two decoded sub-list classes are appended; a non-empty
    /// class-`0` count is left without records on purpose.
    fn one_record(name: &str, sub_lists: [u32; 6]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_le_bytes()); // count
        body.extend_from_slice(&149u32.to_le_bytes()); // index
        body.extend_from_slice(&2u32.to_le_bytes()); // width
        body.extend_from_slice(&3u32.to_le_bytes()); // height
        body.extend_from_slice(&5u32.to_le_bytes()); // regions
        body.extend_from_slice(&[0u8; 5 * 8]); // +0x30
        body.extend_from_slice(&[0u8; 16]); // +0x2C, +0x1E0, +0x1C0, +0x1C4
        body.extend_from_slice(&[0u8; 4]); // +0x1C8
        body.extend_from_slice(&[0u8; 8]); // +0x1CC, +0x1D0
        body.extend_from_slice(&[0u8; 8]); // +0x1D8, +0x1DC
        body.extend_from_slice(&[0u8; TRANSFORM_BYTES]); // +0x1E8
        body.extend_from_slice(&[0u8; 2 * (2 * 3 * 4)]); // the two cell arrays
        body.extend_from_slice(&0u32.to_le_bytes()); // +0x28C
        body.extend_from_slice(&0u32.to_le_bytes()); // +0x290
        body.extend_from_slice(&[0u8; 8]); // +0x10, +0x14
        push_text(&mut body, name);
        body.extend_from_slice(&0u32.to_le_bytes()); // description
        // Each sub-list is one `0x48F120` call: its count, then its records.
        for (slot, count) in sub_lists.iter().enumerate() {
            body.extend_from_slice(&count.to_le_bytes());
            for _ in 0..*count {
                match slot {
                    // `0x47DD70`: the list index, then one text.
                    0 | 1 => {
                        body.extend_from_slice(&0u32.to_le_bytes());
                        push_text(&mut body, "");
                    }
                    // `0x482690`: two words, two texts, one word.
                    2 => {
                        body.extend_from_slice(&[0u8; 12]);
                        push_text(&mut body, "");
                        push_text(&mut body, "");
                        body.extend_from_slice(&[0u8; 4]);
                    }
                    // The class-`0` grammar is not decoded: the walk stops here.
                    _ => {}
                }
            }
        }
        body
    }

    /// The leading word is `238` and the cursor follows it: the map list's count
    /// sits at `0x14`, the sample the retail copy measured.
    #[test]
    fn the_map_list_starts_at_the_handoff_cursor() {
        let section = section(&7u32.to_le_bytes());
        assert_eq!(section.lead(), 0xEE);
        assert_eq!(section.cursor(), 0x14);
    }

    /// The count and the record's own fields decode, and the placement list
    /// stops the walk by name.
    #[test]
    fn the_count_and_the_first_record_decode() {
        let section = section(&one_record("新規マップ", [3, 0, 0, 1, 0, 2]));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert_eq!(list.at, 0x14);
        assert_eq!(list.count, 1);
        assert!(list.records.is_empty(), "an unterminated record is not counted");
        let stop = list.stop.expect("the stop is named");
        assert!(stop.contains("index 149"), "{stop}");
        assert!(stop.contains("0x475940"), "{stop}");
        assert!(stop.contains(SATD_MAP_LIST), "{stop}");
    }

    /// The two decoded sub-list grammars walk inside a record: the `0x196` and
    /// `0xCE` records are consumed before the record's unread tail stops it.
    #[test]
    fn the_decoded_sub_list_grammars_walk_inside_a_record() {
        let section = section(&one_record("マップ", [1, 0, 1, 0, 0, 0]));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.records.is_empty(), "the tail is unread, so nothing is counted");
        let stop = list.stop.expect("the stop is named");
        // The walk passed the three lists of the fixture (1 event, 0, 1 place)
        // and stopped on the tail, which the fixture leaves empty.
        assert!(stop.contains("sixth list"), "{stop}");
    }

    /// A truncated section fails by name instead of reading past its end.
    #[test]
    fn a_short_section_fails_by_name() {
        let section = section(&1u32.to_le_bytes());
        let error = decode(&section, 0x524).expect_err("the record is truncated");
        assert!(error.to_string().contains("before record index"), "{error}");
    }

    /// A region count the fixed field cannot hold is refused, not truncated.
    #[test]
    fn an_oversized_region_count_fails_by_name() {
        let mut body = one_record("map", [0; 6]);
        body[16..20].copy_from_slice(&9u32.to_le_bytes());
        let section = section(&body);
        let error = decode(&section, 0x524).expect_err("nine regions do not fit 0x38 bytes");
        assert!(error.to_string().contains("region pairs"), "{error}");
    }

    /// A container tag below the editor gate is refused by name.
    #[test]
    fn an_editor_tag_is_refused_by_name() {
        let section = section(&one_record("map", [0; 6]));
        let error = decode(&section, 0x400).expect_err("the editor block is not modelled");
        assert!(error.to_string().contains("0x47DA60"), "{error}");
    }
}
