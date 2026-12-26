//! 少しずつ読んでも、元の内容になることの確認。

use std::{
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::Arc,
};

use krkrz_xp3::{Archive, Cipher, Decryptor};

struct PositionXor;

impl Cipher for PositionXor {
    fn decryptor(&self, hash: u32) -> Box<dyn Decryptor> {
        Box::new(PositionXorKey(hash as u8))
    }
}

struct PositionXorKey(u8);

impl Decryptor for PositionXorKey {
    fn decrypt(&self, offset: u64, data: &mut [u8]) {
        for (index, byte) in data.iter_mut().enumerate() {
            *byte ^= self.0.wrapping_add((offset + index as u64) as u8);
        }
    }
}

fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [tag, &(body.len() as u64).to_le_bytes()[..], body].concat()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// 無圧縮と圧縮の区間を交互に並べた、保護付きのアーカイブを作る。
fn write_archive(name: &str, content: &[u8]) -> PathBuf {
    let hash = 0x5au32;
    let mut encrypted = content.to_vec();
    PositionXorKey(hash as u8).decrypt(0, &mut encrypted);

    let mut archive = b"XP3\r\n \n\x1a\x8b\x67\x01".to_vec();
    archive.extend([0; 8]);
    let mut segments = Vec::new();
    for (index, part) in encrypted.chunks(70_000).enumerate() {
        let compressed = index % 2 == 1;
        let stored = if compressed { zlib(part) } else { part.to_vec() };
        segments.extend(u32::from(compressed).to_le_bytes());
        for value in [archive.len(), part.len(), stored.len()] {
            segments.extend((value as u64).to_le_bytes());
        }
        archive.extend(stored);
    }
    let file_name: Vec<u8> = "Dir/テスト.BIN"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let info = [
        &0x8000_0000u32.to_le_bytes()[..],
        &(content.len() as u64).to_le_bytes(),
        &(content.len() as u64).to_le_bytes(),
        &(file_name.len() as u16 / 2).to_le_bytes(),
        &file_name,
    ]
    .concat();
    let entry = [
        chunk(b"info", &info),
        chunk(b"segm", &segments),
        chunk(b"adlr", &hash.to_le_bytes()),
    ];
    let index = chunk(b"File", &entry.concat());
    let stored = zlib(&index);
    let index_offset = archive.len() as u64;
    archive[11..19].copy_from_slice(&index_offset.to_le_bytes());
    archive.push(1);
    archive.extend((stored.len() as u64).to_le_bytes());
    archive.extend((index.len() as u64).to_le_bytes());
    archive.extend(stored);

    let path = std::env::temp_dir().join(format!("krkrz-xp3-{}-{name}.xp3", std::process::id()));
    std::fs::write(&path, archive).unwrap();
    path
}

#[test]
fn reads_and_seeks_across_segments() {
    let content: Vec<u8> = (0..300_000u32).map(|value| ((value * 31) >> 5) as u8).collect();
    let path = write_archive("seek", &content);
    let archive = Archive::open(&path, Some(Arc::new(PositionXor))).unwrap();
    let mut reader = archive.reader(archive.find("dir\\テスト.bin").unwrap()).unwrap();

    let mut whole = Vec::new();
    reader.read_to_end(&mut whole).unwrap();
    assert!(whole == content);

    for start in [299_999, 0, 69_990, 139_000, 100_000, 215_000] {
        reader.seek(SeekFrom::Start(start as u64)).unwrap();
        let mut part = vec![0; 80_000.min(content.len() - start)];
        reader.read_exact(&mut part).unwrap();
        assert!(part == content[start..start + part.len()], "{start}");
    }
    drop((reader, archive));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn leaves_protected_files_as_they_are_without_cipher() {
    let path = write_archive("plain", b"content");
    let archive = Archive::open(&path, None).unwrap();
    let mut stored = Vec::new();
    archive
        .reader(&archive.entries()[0])
        .unwrap()
        .read_to_end(&mut stored)
        .unwrap();
    PositionXorKey(0x5a).decrypt(0, &mut stored);
    assert_eq!(stored, b"content");
    drop(archive);
    std::fs::remove_file(path).unwrap();
}
