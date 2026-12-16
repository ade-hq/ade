use super::*;

fn entry(tar: &mut tar::Builder<Vec<u8>>, name: &str, target: Option<&str>, kind: EntryType) {
    let mut header = tar::Header::new_gnu();
    header.set_path(name).unwrap();
    header.set_mode(0o644);
    header.set_size(0);
    header.set_entry_type(kind);
    if let Some(target) = target {
        header.set_link_name_literal(target.as_bytes()).unwrap();
    }
    header.set_cksum();
    tar.append(&header, io::empty()).unwrap();
}

#[test]
fn refuses_invalid_internal_archive_links() {
    let sandbox = tempfile::tempdir().unwrap();
    let outside = sandbox.path().join("outside");
    fs::write(&outside, b"outside the archive").unwrap();
    let absolute = outside.to_str().unwrap();

    for (name, links, expected) in [
        (
            "escaping",
            &[("alias", "../outside")][..],
            "an archive link leaves the archive",
        ),
        (
            "absolute",
            &[("alias", absolute)][..],
            "an archive link leaves the archive",
        ),
        (
            "cycle",
            &[("a", "b"), ("b", "a")][..],
            "the archive has a link cycle",
        ),
        (
            "directory",
            &[("alias", "folder")][..],
            "an archive link needs a regular file",
        ),
        (
            "duplicate",
            &[("alias", "file"), ("alias", "file")][..],
            "an entry names a path twice",
        ),
    ] {
        let mut tar = tar::Builder::new(Vec::new());
        entry(&mut tar, "folder", None, EntryType::Directory);
        entry(&mut tar, "file", None, EntryType::Regular);
        for (name, target) in links {
            entry(&mut tar, name, Some(target), EntryType::Symlink);
        }
        let destination = sandbox.path().join(name);
        fs::create_dir(&destination).unwrap();
        let archive = tar.into_inner().unwrap();
        let result = extract_tar_stream(
            archive.as_slice(),
            &destination,
            &Rule {
                strip_first: false,
                only: None,
                links: Links::WithinArchive,
                file_limit: 64 * 1024,
                total_limit: 64 * 1024,
                stream_limit: 64 * 1024,
            },
        );
        assert_eq!(result, Err(ArchiveError(expected)), "{name}");
    }
    assert_eq!(fs::read(outside).unwrap(), b"outside the archive");
}
