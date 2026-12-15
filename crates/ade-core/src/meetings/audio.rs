use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use ade_platform::{Paths, open_regular_nofollow};
use tokio::{sync::watch, time::Instant};

use super::{Failure, Speaker, Track};

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TRACK_MS: u64 = 60 * 60 * 1_000;

pub(super) fn stage(
    paths: &dyn Paths,
    directory: &Path,
    inputs: Vec<(PathBuf, Option<Speaker>)>,
    signal: &watch::Receiver<bool>,
    deadline: Instant,
) -> Result<Vec<Track>, Failure> {
    paths
        .ensure_private_dir(directory)
        .map_err(|_| Failure::Storage)?;
    let mut remaining = MAX_BYTES;
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut buffer = vec![0_u8; 128 * 1024];
    for (index, (input, speaker)) in inputs.into_iter().enumerate() {
        check(signal, deadline)?;
        let canonical = input.canonicalize().map_err(|_| Failure::InvalidAudio)?;
        if !seen.insert(canonical) {
            return Err(Failure::InvalidAudio);
        }
        let mut source = open_regular_nofollow(&input).map_err(|_| Failure::InvalidAudio)?;
        let bytes = source.metadata().map_err(|_| Failure::InvalidAudio)?.len();
        remaining = remaining.checked_sub(bytes).ok_or(Failure::InvalidAudio)?;
        wav_duration(&mut source, bytes).map_err(|_| Failure::InvalidAudio)?;
        source.rewind().map_err(|_| Failure::InvalidAudio)?;
        let path = directory.join(format!("{index}.wav"));
        let mut target = paths
            .create_private_file(&path)
            .map_err(|_| Failure::Storage)?;
        let mut source = source.take(bytes);
        loop {
            check(signal, deadline)?;
            let count = source
                .read(&mut buffer)
                .map_err(|_| Failure::InvalidAudio)?;
            if count == 0 {
                break;
            }
            target
                .write_all(&buffer[..count])
                .map_err(|_| Failure::Storage)?;
        }
        target.sync_all().map_err(|_| Failure::Storage)?;
        if source.limit() != 0 {
            return Err(Failure::InvalidAudio);
        }
        drop(target);
        let mut staged = open_regular_nofollow(&path).map_err(|_| Failure::Storage)?;
        let duration_ms = wav_duration(&mut staged, bytes).map_err(|_| Failure::InvalidAudio)?;
        tracks.push(Track {
            path,
            duration_ms,
            speaker,
        });
    }
    Ok(tracks)
}

fn check(signal: &watch::Receiver<bool>, deadline: Instant) -> Result<(), Failure> {
    if *signal.borrow() {
        Err(Failure::Cancelled)
    } else if Instant::now() >= deadline {
        Err(Failure::Timeout)
    } else {
        Ok(())
    }
}

/// Accept the bounded PCM WAV subset that Whisper can read directly.
pub(super) fn wav_duration(file: &mut File, bytes: u64) -> io::Result<u64> {
    let invalid = || io::Error::other("expected a PCM WAV recording within the import limits");
    let mut header = [0_u8; 12];
    file.read_exact(&mut header)?;
    let declared = u64::from(word(&header[4..8])) + 8;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" || declared != bytes {
        return Err(invalid());
    }
    let mut pos = 12;
    let mut format = None;
    let mut data = None;
    for _ in 0..128 {
        if pos == bytes {
            break;
        }
        let mut chunk = [0_u8; 8];
        file.read_exact(&mut chunk)?;
        let length = u64::from(word(&chunk[4..]));
        pos += 8 + length + (length % 2);
        if pos > bytes {
            return Err(invalid());
        }
        match &chunk[..4] {
            b"fmt " if format.is_none() && length >= 16 => {
                let mut pcm = [0_u8; 16];
                file.read_exact(&mut pcm)?;
                let channels = half(&pcm[2..4]);
                let rate = word(&pcm[4..8]);
                let byte_rate = word(&pcm[8..12]);
                let alignment = half(&pcm[12..14]);
                if half(&pcm[..2]) != 1
                    || !(1..=2).contains(&channels)
                    || !(8_000..=48_000).contains(&rate)
                    || half(&pcm[14..]) != 16
                    || alignment != channels * 2
                    || byte_rate != rate * u32::from(alignment)
                {
                    return Err(invalid());
                }
                format = Some((u64::from(byte_rate), u64::from(alignment)));
            }
            b"data" if format.is_some() && data.is_none() => data = Some(length),
            b"fmt " | b"data" => return Err(invalid()),
            _ => {}
        }
        file.seek(SeekFrom::Start(pos))?;
    }
    let (rate, alignment) = format.ok_or_else(invalid)?;
    let data = data.ok_or_else(invalid)?;
    let duration_ms = (data * 1_000).div_ceil(rate);
    if pos != bytes || data % alignment != 0 || duration_ms == 0 || duration_ms > MAX_TRACK_MS {
        return Err(invalid());
    }
    Ok(duration_ms)
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("fixed WAV field"))
}

fn half(bytes: &[u8]) -> u16 {
    u16::from_le_bytes(bytes.try_into().expect("fixed WAV field"))
}
