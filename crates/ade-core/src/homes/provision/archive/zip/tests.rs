//! Zip extraction safety (ADE-276): the tar reader's rules on zip archives, on every OS.

use std::io::Cursor;

use super::*;

const UNIX: u16 = (3 << 8) | 20;
const DOS: u16 = 20;

#[derive(Clone)]
struct Item {
    name: Vec<u8>,
    data: Vec<u8>,
    method: u16,
    made_by: u16,
    external: u32,
    flags: u16,
    /// Overrides of what the headers declare.
    size: Option<u32>,
    crc: Option<u32>,
}

impl Item {
    fn stored(name: &str, data: &[u8]) -> Item {
        Item {
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            method: STORED,
            made_by: DOS,
            external: 0,
            flags: 0,
            size: None,
            crc: None,
        }
    }

    fn deflated(name: &str, data: &[u8]) -> Item {
        Item {
            method: DEFLATED,
            ..Item::stored(name, data)
        }
    }

    fn folder(name: &str) -> Item {
        Item {
            external: DOS_DIRECTORY,
            ..Item::stored(name, b"")
        }
    }

    fn unix(self, mode: u32) -> Item {
        Item {
            made_by: UNIX,
            external: mode << 16,
            ..self
        }
    }

    /// Marks the name as UTF-8 (general-purpose bit 11), as archivers do for a name outside
    /// ASCII.
    fn utf8(self) -> Item {
        Item {
            flags: self.flags | UTF8_FLAG,
            ..self
        }
    }

    fn compressed(&self) -> Vec<u8> {
        if self.method != DEFLATED {
            return self.data.clone();
        }
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&self.data).unwrap();
        encoder.finish().unwrap()
    }

    fn crc(&self) -> u32 {
        self.crc.unwrap_or_else(|| {
            let mut crc = flate2::Crc::new();
            crc.update(&self.data);
            crc.sum()
        })
    }

    fn size(&self) -> u32 {
        self.size.unwrap_or(self.data.len() as u32)
    }

    /// The local header and the data.
    fn local(&self) -> Vec<u8> {
        let compressed = self.compressed();
        let described = self.flags & DESCRIPTOR_FLAG != 0;
        let mut out = Vec::new();
        out.extend(LOCAL_SIGNATURE.to_le_bytes());
        out.extend(20u16.to_le_bytes());
        out.extend(self.flags.to_le_bytes());
        out.extend(self.method.to_le_bytes());
        out.extend([0; 4]);
        for value in [self.crc(), compressed.len() as u32, self.size()] {
            out.extend(if described { 0 } else { value }.to_le_bytes());
        }
        out.extend((self.name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(&self.name);
        out.extend(&compressed);
        if described {
            out.extend(0x0807_4b50u32.to_le_bytes());
            for value in [self.crc(), compressed.len() as u32, self.size()] {
                out.extend(value.to_le_bytes());
            }
        }
        out
    }

    fn central(&self, offset: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(CENTRAL_SIGNATURE.to_le_bytes());
        out.extend(self.made_by.to_le_bytes());
        out.extend(20u16.to_le_bytes());
        out.extend(self.flags.to_le_bytes());
        out.extend(self.method.to_le_bytes());
        out.extend([0; 4]);
        out.extend(self.crc().to_le_bytes());
        out.extend((self.compressed().len() as u32).to_le_bytes());
        out.extend(self.size().to_le_bytes());
        out.extend((self.name.len() as u16).to_le_bytes());
        out.extend([0; 8]);
        out.extend(self.external.to_le_bytes());
        out.extend(offset.to_le_bytes());
        out.extend(&self.name);
        out
    }
}

fn end(count: usize, central_size: usize, central_offset: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(END_SIGNATURE.to_le_bytes());
    out.extend([0; 4]);
    out.extend((count as u16).to_le_bytes());
    out.extend((count as u16).to_le_bytes());
    out.extend((central_size as u32).to_le_bytes());
    out.extend((central_offset as u32).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

fn zip(items: &[Item]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for item in items {
        central.extend(item.central(out.len() as u32));
        out.extend(item.local());
    }
    let offset = out.len();
    out.extend(&central);
    out.extend(end(items.len(), central.len(), offset));
    out
}

pub(in crate::homes::provision) fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let items: Vec<_> = entries
        .iter()
        .map(|(name, data)| Item::stored(name, data))
        .collect();
    zip(&items)
}

fn rule(links: Links) -> Rule<'static> {
    Rule {
        strip_first: false,
        only: None,
        links,
        file_limit: 1 << 20,
        total_limit: 1 << 20,
        stream_limit: 1 << 20,
    }
}

fn unpack(bytes: &[u8], rule: &Rule<'_>) -> (tempfile::TempDir, Result<(), ArchiveError>) {
    let sandbox = tempfile::tempdir().unwrap();
    let dest = sandbox.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let result = extract_zip(Cursor::new(bytes), &dest, rule);
    (sandbox, result)
}

fn refused(bytes: &[u8], rule: &Rule<'_>) -> &'static str {
    let (sandbox, result) = unpack(bytes, rule);
    let error = result.expect_err("the archive is refused");
    // Nothing lands beside the destination.
    let beside: Vec<_> = fs::read_dir(sandbox.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(beside, ["dest"], "{}", error.0);
    error.0
}

#[test]
fn extracts_stored_deflated_folders_and_modes() {
    let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let mut described = Item::deflated("pkg/lib/described.txt", b"through a data descriptor");
    described.flags |= DESCRIPTOR_FLAG;
    let bytes = zip(&[
        Item::folder("pkg/"),
        Item::stored("pkg/readme.txt", b"hello"),
        Item::deflated("pkg/lib/big.bin", &big),
        Item::stored("pkg/bin/tool", b"#!/bin/sh\n").unix(0o100_755),
        Item::stored("pkg/plain", b"data").unix(0o100_644),
        Item::stored("pkg/empty/", b"").unix(0o040_755),
        described,
    ]);
    let (sandbox, result) = unpack(
        &bytes,
        &Rule {
            strip_first: true,
            ..rule(Links::Refuse)
        },
    );
    result.expect("a plain archive extracts");
    let dest = sandbox.path().join("dest");
    assert_eq!(fs::read(dest.join("readme.txt")).unwrap(), b"hello");
    assert_eq!(fs::read(dest.join("lib/big.bin")).unwrap(), big);
    assert_eq!(
        fs::read(dest.join("lib/described.txt")).unwrap(),
        b"through a data descriptor"
    );
    assert!(dest.join("empty").is_dir());
    assert!(ade_platform::is_runnable_file(&dest.join("bin/tool")));
    let plain = fs::metadata(dest.join("plain")).unwrap();
    assert_eq!(ade_platform::permission_bits(&plain) & 0o111, 0);
}

#[test]
fn keeps_only_the_named_paths() {
    let bytes = zip(&[Item::stored("a.txt", b"a"), Item::stored("b.txt", b"b")]);
    let only = ["b.txt"];
    let (sandbox, result) = unpack(
        &bytes,
        &Rule {
            only: Some(&only),
            ..rule(Links::Refuse)
        },
    );
    result.unwrap();
    let dest = sandbox.path().join("dest");
    assert!(!dest.join("a.txt").exists());
    assert_eq!(fs::read(dest.join("b.txt")).unwrap(), b"b");
}

#[test]
fn refuses_names_that_leave_or_mislead() {
    for name in [
        "../evil",
        "a/../../evil",
        "/abs",
        "C:/x",
        "a\\b",
        "..\\evil",
        "a//b",
        "./a",
        "a/./b",
        "con.txt",
        "dir/NUL",
        "trailing.",
        "trailing ",
        "nul\0byte",
        "tab\there",
        "what?",
        "pipe|name",
        "",
        "/",
    ] {
        assert_eq!(
            refused(&zip(&[Item::stored(name, b"x")]), &rule(Links::Refuse)),
            "an entry's name is not a plain relative path",
            "{name:?}"
        );
    }
}

#[test]
fn refuses_names_that_are_not_utf8() {
    let mut latin = Item::stored("x", b"x");
    latin.name = b"caf\xe9".to_vec();
    assert_eq!(
        refused(&zip(&[latin.clone()]), &rule(Links::Refuse)),
        "an entry's name is not UTF-8"
    );
    latin.flags |= UTF8_FLAG;
    assert_eq!(
        refused(&zip(&[latin]), &rule(Links::Refuse)),
        "an entry's name is not UTF-8"
    );
    let mut flagged = Item::stored("кириллица.txt", b"x");
    flagged.flags |= UTF8_FLAG;
    let (_sandbox, result) = unpack(&zip(&[flagged]), &rule(Links::Refuse));
    result.expect("a flagged UTF-8 name extracts");
}

#[test]
fn links_follow_the_rule() {
    let link = Item::stored("pkg/alias", b"real.txt").unix(0o120_777);
    let real = Item::stored("pkg/real.txt", b"content");
    let bytes = zip(&[real.clone(), link.clone()]);
    assert_eq!(
        refused(&bytes, &rule(Links::Refuse)),
        "the archive holds a link"
    );

    let (sandbox, result) = unpack(&bytes, &rule(Links::Skip));
    result.unwrap();
    assert!(!sandbox.path().join("dest/pkg/alias").exists());

    let (sandbox, result) = unpack(&bytes, &rule(Links::WithinArchive));
    result.unwrap();
    let alias = sandbox.path().join("dest/pkg/alias");
    assert!(
        fs::symlink_metadata(&alias).unwrap().is_file(),
        "a hard link, not a symlink"
    );
    assert_eq!(fs::read(alias).unwrap(), b"content");

    for target in ["../../outside", "/etc/passwd"] {
        let escaping = Item::stored("pkg/alias", target.as_bytes()).unix(0o120_777);
        assert_eq!(
            refused(&zip(&[real.clone(), escaping]), &rule(Links::WithinArchive)),
            "an archive link leaves the archive",
            "{target}"
        );
    }
}

#[test]
fn refuses_special_files_and_mismatched_types() {
    let fifo = Item::stored("pipe", b"").unix(0o010_644);
    assert_eq!(
        refused(&zip(&[fifo]), &rule(Links::Refuse)),
        "the archive holds a special file"
    );
    let folder_named_file = Item::stored("folder", b"").unix(0o040_755);
    assert_eq!(
        refused(&zip(&[folder_named_file]), &rule(Links::Refuse)),
        "an entry's name and type disagree"
    );
}

#[test]
fn applies_the_size_limits() {
    let data = vec![7u8; 4096];
    let bytes = zip(&[Item::deflated("a", &data), Item::deflated("b", &data)]);
    assert_eq!(
        refused(
            &bytes,
            &Rule {
                file_limit: 4095,
                ..rule(Links::Refuse)
            }
        ),
        "a file or the archive is larger than the limit"
    );
    assert_eq!(
        refused(
            &bytes,
            &Rule {
                total_limit: 8191,
                ..rule(Links::Refuse)
            }
        ),
        "a file or the archive is larger than the limit"
    );
    // The declared total is checked before any file is written.
    let (sandbox, result) = unpack(
        &bytes,
        &Rule {
            stream_limit: 8191,
            ..rule(Links::Refuse)
        },
    );
    assert_eq!(
        result.unwrap_err().0,
        "the archive unpacks to more than the limit"
    );
    assert_eq!(
        fs::read_dir(sandbox.path().join("dest")).unwrap().count(),
        0
    );
}

#[test]
fn checks_declared_sizes_and_checksums() {
    let data = vec![1u8; 10_000];
    let more = Item {
        size: Some(9_999),
        ..Item::deflated("more", &data)
    };
    assert_eq!(
        refused(&zip(&[more]), &rule(Links::Refuse)),
        "an entry unpacks to more than it declares"
    );
    let less = Item {
        size: Some(10_001),
        ..Item::deflated("less", &data)
    };
    assert_eq!(
        refused(&zip(&[less]), &rule(Links::Refuse)),
        "an entry unpacks to less than it declares"
    );
    let stored = Item {
        size: Some(9_999),
        ..Item::stored("stored", &data)
    };
    assert_eq!(
        refused(&zip(&[stored]), &rule(Links::Refuse)),
        "a stored entry's sizes disagree"
    );
    let corrupt = Item {
        crc: Some(0xdead_beef),
        ..Item::deflated("crc", &data)
    };
    assert_eq!(
        refused(&zip(&[corrupt]), &rule(Links::Refuse)),
        "an entry's checksum does not match"
    );
}

#[test]
fn refuses_duplicates_and_shared_bytes() {
    let twice = zip(&[Item::stored("same", b"1"), Item::stored("same", b"2")]);
    assert_eq!(
        refused(&twice, &rule(Links::Refuse)),
        "an entry names a path twice"
    );

    // B's header and data hide inside A's stored data; the directory names both.
    let inner = Item::stored("b", b"bbbb");
    let mut hidden = b"aa".to_vec();
    hidden.extend(inner.local());
    let outer = Item::stored("a", &hidden);
    let mut bytes = outer.local();
    let inner_offset = (LOCAL_SIZE as usize) + 1 + 2;
    let mut central = outer.central(0);
    central.extend(inner.central(inner_offset as u32));
    let offset = bytes.len();
    bytes.extend(&central);
    bytes.extend(end(2, central.len(), offset));
    assert_eq!(
        refused(&bytes, &rule(Links::Refuse)),
        "two entries share bytes"
    );
}

/// Names a case-insensitive file system (Windows, macOS) would take for one place are refused
/// before a byte is written, implicit folders and links within the archive included.
#[test]
fn refuses_names_that_differ_only_in_case() {
    let real = Item::stored("pkg/real.txt", b"content");
    let cases = [
        (
            vec![Item::stored("Dir/a", b"1"), Item::stored("dir/b", b"2")],
            "two names differ only in case",
        ),
        (
            vec![Item::stored("A.txt", b"1"), Item::stored("a.txt", b"2")],
            "two names differ only in case",
        ),
        (
            vec![Item::folder("Pkg/"), Item::stored("pkg/a", b"1")],
            "two names differ only in case",
        ),
        (
            vec![
                Item::stored("x/\u{c4}/a", b"1").utf8(),
                Item::stored("x/\u{e4}/b", b"2").utf8(),
            ],
            "two names differ only in case",
        ),
        (
            // The Kelvin sign folds to `k` on macOS.
            vec![
                Item::stored("\u{212a}", b"1").utf8(),
                Item::stored("k", b"2"),
            ],
            "two names differ only in case",
        ),
        (
            vec![
                real.clone(),
                Item::stored("pkg/REAL.TXT", b"real.txt").unix(0o120_777),
            ],
            "two names differ only in case",
        ),
        (
            vec![Item::stored("a", b"1"), Item::stored("a/b", b"2")],
            "a name is both a file and a folder",
        ),
        (
            vec![Item::folder("a/"), Item::stored("a", b"1")],
            "a name is both a file and a folder",
        ),
    ];
    for (items, expected) in cases {
        let (sandbox, result) = unpack(&zip(&items), &rule(Links::WithinArchive));
        let names: Vec<_> = items
            .iter()
            .map(|item| String::from_utf8_lossy(&item.name).into_owned())
            .collect();
        assert_eq!(
            result.err().map(|error| error.0),
            Some(expected),
            "{names:?}"
        );
        let written = fs::read_dir(sandbox.path().join("dest")).unwrap().count();
        assert_eq!(written, 0, "nothing is written for {names:?}");
    }
}

#[test]
fn refuses_what_it_does_not_read() {
    let mut encrypted = Item::stored("secret", b"x");
    encrypted.flags |= 1;
    assert_eq!(
        refused(&zip(&[encrypted]), &rule(Links::Refuse)),
        "the archive is encrypted"
    );
    let bzip2 = Item {
        method: 12,
        ..Item::stored("b", b"x")
    };
    assert_eq!(
        refused(&zip(&[bzip2]), &rule(Links::Refuse)),
        "an entry uses an unsupported compression method"
    );
    let huge = Item {
        size: Some(u32::MAX),
        ..Item::deflated("huge", b"x")
    };
    assert_eq!(
        refused(&zip(&[huge]), &rule(Links::Refuse)),
        "zip64 archives are not supported"
    );
}

#[test]
fn refuses_damaged_or_ambiguous_layouts() {
    let good = zip(&[Item::stored("file", b"data")]);

    let mut renamed = good.clone();
    renamed[30] = b'F';
    assert_eq!(
        refused(&renamed, &rule(Links::Refuse)),
        "an entry's local header disagrees with the directory"
    );

    let mut trailing = good.clone();
    trailing.extend(b"junk");
    assert_eq!(
        refused(&trailing, &rule(Links::Refuse)),
        "the archive is not a readable zip"
    );

    let mut prefixed = b"MZ".to_vec();
    prefixed.extend(&good);
    assert_eq!(
        refused(&prefixed, &rule(Links::Refuse)),
        "the archive's directory is not where its end record says"
    );

    assert_eq!(
        refused(&good[..good.len() - 1], &rule(Links::Refuse)),
        "the archive is not a readable zip"
    );
    assert_eq!(
        refused(b"not a zip at all", &rule(Links::Refuse)),
        "the archive is not a readable zip"
    );
}
