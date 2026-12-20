use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use ade_platform::Paths;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::wire::owner_pages::MediaInput;

const MIB: u64 = 1024 * 1024;
pub(super) const ROUND_LIMIT: u64 = 256 * MIB;
use crate::store::owner_pages::MEDIA_DIRECTORY;

pub(super) struct Staged {
    pub(super) metadata: Value,
    pub(super) digest: [u8; 32],
    pub(super) source: PathBuf,
    path: Option<PathBuf>,
}

impl Staged {
    pub(super) fn keep(&mut self) {
        self.path = None;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) fn open_allowed(path: &Path, roots: &[PathBuf]) -> io::Result<(PathBuf, File)> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let resolved = path.canonicalize()?;
    if !roots.iter().any(|root| resolved.starts_with(root)) || !resolved.metadata()?.is_file() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = File::open(&resolved)?;
    let opened = file.metadata()?;
    let found = resolved.metadata()?;
    if !opened.is_file() || !same_file(&opened, &found) || resolved.canonicalize()? != resolved {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((resolved, file))
}

fn same_file(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    left.created().ok() == right.created().ok()
        && left.modified().ok() == right.modified().ok()
        && left.len() == right.len()
}

fn recognized(data: &[u8]) -> Option<(&'static str, u64)> {
    let at = |n, value: &[u8]| data.get(n..).is_some_and(|tail| tail.starts_with(value));
    Some(if at(0, b"\x89PNG\r\n\x1a\n") && at(12, b"IHDR") {
        ("image/png", 16 * MIB)
    } else if at(0, b"\xff\xd8\xff") && data.len() >= 8 {
        ("image/jpeg", 16 * MIB)
    } else if (at(0, b"GIF87a") || at(0, b"GIF89a")) && data.len() >= 13 {
        ("image/gif", 16 * MIB)
    } else if at(0, b"RIFF")
        && at(8, b"WEBP")
        && (at(12, b"VP8 ") || at(12, b"VP8L") || at(12, b"VP8X"))
    {
        ("image/webp", 16 * MIB)
    } else if at(4, b"ftyp") && (at(8, b"avif") || at(8, b"avis")) {
        ("image/avif", 16 * MIB)
    } else if at(4, b"ftyp")
        && (at(8, b"isom") || at(8, b"iso2") || at(8, b"mp4") || at(8, b"avc1") || at(8, b"M4V "))
    {
        ("video/mp4", 128 * MIB)
    } else if at(0, b"\x1a\x45\xdf\xa3") && data.windows(4).any(|w| w == b"webm") {
        ("video/webm", 128 * MIB)
    } else if at(0, b"RIFF") && at(8, b"WAVE") && at(12, b"fmt ") {
        ("audio/wav", 24 * MIB)
    } else if at(0, b"OggS\0") && data.len() >= 27 {
        ("audio/ogg", 24 * MIB)
    } else if (at(0, b"ID3") && data.len() >= 10)
        || matches!(data, [0xff, second, third, _, ..] if second & 0xe6 == 0xe2 && third & 0xf0 != 0xf0)
    {
        ("audio/mpeg", 24 * MIB)
    } else {
        return None;
    })
}

fn extension_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        _ => return None,
    })
}

pub(super) fn stage(
    paths: &dyn Paths,
    input: &MediaInput,
    roots: &[PathBuf],
    remaining: u64,
    copy: bool,
) -> io::Result<Staged> {
    let source = Path::new(&input.path);
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && s.chars().count() <= 200 && !s.contains('\\'))
        .ok_or(io::ErrorKind::InvalidInput)?;
    if input
        .label
        .as_ref()
        .is_some_and(|s| s.trim().is_empty() || s.chars().count() > 200)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (resolved, mut file) = open_allowed(source, roots)?;
    let size = file.metadata()?.len();
    if size == 0 || size > remaining {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut header = [0; 1024];
    let header_size = size.min(header.len() as u64) as usize;
    file.read_exact(&mut header[..header_size])?;
    let (kind, limit) = recognized(&header[..header_size]).ok_or(io::ErrorKind::InvalidData)?;
    if size > limit || extension_type(source) != Some(kind) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let id = Uuid::now_v7().to_string();
    let mut staged = Staged {
        metadata: json!({"id":id,"name":name,"media_type":kind,"size_bytes":size,
                         "label":input.label,"view":input.view.as_deref().unwrap_or("other"),
                         "before":input.before.unwrap_or(false)}),
        digest: [0; 32],
        source: resolved,
        path: None,
    };
    let mut output = if copy {
        let directory = paths.dirs().state.join(MEDIA_DIRECTORY);
        paths
            .ensure_private_dir(&directory)
            .map_err(io::Error::other)?;
        let path = directory.join(format!("{id}.staged"));
        let file = paths.create_private_file(&path).map_err(io::Error::other)?;
        staged.path = Some(path);
        Some(file)
    } else {
        None
    };
    let mut hash = Sha256::new();
    let mut bytes_read = 0;
    file.rewind()?;
    let mut stream = file.take(size + 1);
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes_read += count as u64;
        hash.update(&buffer[..count]);
        if let Some(file) = &mut output {
            file.write_all(&buffer[..count])?;
        }
    }
    if bytes_read != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(file) = output {
        paths.sync_file(&file).map_err(io::Error::other)?;
        drop(file);
        let from = staged.path.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let final_path = from.with_file_name(id);
        match paths.durable_rename(from, &final_path) {
            Ok(()) => staged.path = Some(final_path),
            Err(error) => {
                if matches!(error, ade_platform::PlatformError::NotDurable { .. }) {
                    staged.path = Some(final_path);
                }
                return Err(io::Error::other(error));
            }
        }
    }
    staged.digest = hash.finalize().into();
    Ok(staged)
}

pub(super) fn read(paths: &dyn Paths, id: &str, size: u64, offset: u64) -> io::Result<Value> {
    let mut file = File::open(paths.dirs().state.join(MEDIA_DIRECTORY).join(id))?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; (size - offset).min(MIB) as usize];
    file.read_exact(&mut bytes)?;
    let next = offset + bytes.len() as u64;
    Ok(
        json!({"offset":offset,"data":STANDARD.encode(bytes),"next_offset":(next<size).then_some(next)}),
    )
}
