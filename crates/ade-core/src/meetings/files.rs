use std::{
    fs,
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use ade_platform::{Paths, open_regular_nofollow};
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

use super::{Failure, Segment, job::Job};

pub(super) fn remove_file(path: &Path) -> io::Result<()> {
    absent_ok(fs::remove_file(path))
}

pub(super) fn remove_dir(path: &Path) -> io::Result<()> {
    absent_ok(fs::remove_dir_all(path))
}

fn absent_ok(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

pub(super) fn directories(path: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut directories = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            directories.push(entry.path());
        }
    }
    Ok(directories)
}

pub(super) fn remove_temporaries(path: &Path) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some((kind, id)) = name.split_once(".tmp-")
            && matches!(kind, "meeting" | "transcript" | "edits")
            && Uuid::parse_str(id).is_ok()
        {
            remove_file(&entry.path())?;
        }
    }
    Ok(())
}

pub(super) fn read_limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    read_bounded(open_regular_nofollow(path)?, max)
}

pub(super) fn read_bounded(reader: impl Read, max: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::other("meeting file exceeds its size limit"));
    }
    Ok(bytes)
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path, max: u64) -> io::Result<T> {
    serde_json::from_slice(&read_limited(path, max)?).map_err(io::Error::other)
}

pub(super) fn replace_json<T: Serialize + ?Sized>(
    paths: &dyn Paths,
    path: &Path,
    data: &T,
) -> io::Result<()> {
    replace_file(
        paths,
        path,
        |file| serde_json::to_writer(file, data).map_err(io::Error::other),
        || Ok(()),
    )
}

pub(super) fn replace_transcript(
    paths: &dyn Paths,
    path: &Path,
    segments: &[Segment],
    job: &Job,
) -> Result<(), Failure> {
    let result = replace_file(
        paths,
        path,
        |file| {
            let mut writer = BufWriter::new(job.io(file));
            serde_json::to_writer(&mut writer, segments)?;
            writer.flush()
        },
        || job.check_io(),
    );
    job.check()?;
    result.map_err(|_| Failure::Storage)
}

fn replace_file(
    paths: &dyn Paths,
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    check: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    check()?;
    let temp = path.with_extension(format!("tmp-{}", Uuid::now_v7()));
    let mut file = paths.create_private_file(&temp).map_err(io::Error::other)?;
    let result = (|| {
        write(&mut file)?;
        file.flush()?;
        check()?;
        file.sync_all()?;
        check()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = remove_file(&temp);
    }
    result
}
