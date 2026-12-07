//! Temporary read-only probe: dump the data-section tail around the table
//! offsets recorded in docs/native-api/srpgstudio.md. Not part of the crate's
//! API; remove when the command-layout table is decoded.

use std::env;
use std::fs::{self, File};
use std::process::ExitCode;

use crysirror_srpgstudio::archive::sdts::{
    read_data_section, read_header, read_store_run,
};
use crysirror_srpgstudio::crypto::{derive_data_schedule, record_material};
use crysirror_srpgstudio::event::DataSection;

fn hexdump(bytes: &[u8], base: usize, from: usize, to: usize) {
    let end = to.min(bytes.len());
    let mut at = from.min(end);
    while at < end {
        let line_end = (at + 16).min(end);
        let hex: String = bytes[at..line_end]
            .iter()
            .map(|b| format!("{b:02x} "))
            .collect();
        let text: String = bytes[at..line_end]
            .iter()
            .map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' })
            .collect();
        println!("{:#08x}  {hex:<48} {text}", base + at);
        at = line_end;
    }
}

fn main() -> ExitCode {
    let dir = env::var_os("SRPG_CENSUS_GAME").expect("SRPG_CENSUS_GAME");
    let dir = std::path::PathBuf::from(dir);
    let system = fs::read(dir.join("system.dat")).expect("system.dat");
    let material = record_material(&system).expect("material");
    let mut file = File::open(dir.join("data.dts")).expect("data.dts");
    let header = read_header(&mut file).expect("header");
    let run_start = *header.groups.last().expect("groups");
    let _stores = read_store_run(&mut file, run_start, header.payload_end).expect("stores");
    let section = read_data_section(&mut file, &header, Some(&derive_data_schedule()))
        .expect("data section");
    let section = DataSection::open(section, &material).expect("section open");
    let bytes = section.bytes();
    println!("section bytes = {}", bytes.len());
    fn utf16(needle: &str) -> Vec<u8> {
        needle.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }
    for needle in ["続きから始める", "タイトル", "はじめから", "ゲーム終了", "ニューゲーム"] {
        let pat = utf16(needle);
        let mut at = 0usize;
        while at + pat.len() <= bytes.len() {
            let Some(pos) = bytes[at..]
                .windows(pat.len())
                .position(|w| w == pat.as_slice())
            else { break };
            let hit = at + pos;
            println!("== hit {needle:?} @{hit:#x}");
            hexdump(bytes, 0, hit.saturating_sub(0x30), (hit + pat.len() + 0x60).min(bytes.len()));
            at = hit + 1;
        }
    }
    ExitCode::SUCCESS
}
