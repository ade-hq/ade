use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    time::Duration,
};

use crate::homes::hashing::sha256_hex;
use ade_platform::Paths;
use flate2::read::GzDecoder;
use serde::Deserialize;
use tokio::process::Command;
use uuid::Uuid;

use super::{Failure, MAX_SEGMENTS, Segment, Speaker, Track, files};

const MAX_OUTPUT: u64 = 4 * 1024 * 1024;

static PINS: LazyLock<Pins> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../runtime/whisper-pins.json"))
        .expect("valid embedded Whisper pins")
});

#[derive(Deserialize)]
struct Pins {
    build: String,
    linux_x64: Artifact,
    linux_arm64: Artifact,
    model_revision: String,
    model: Artifact,
}

#[derive(Deserialize)]
pub(super) struct Artifact {
    name: String,
    bytes: u64,
    sha256: String,
}

pub(super) fn artifact() -> Option<&'static Artifact> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(&PINS.linux_x64),
        ("linux", "aarch64") => Some(&PINS.linux_arm64),
        _ => None,
    }
}

impl Artifact {
    fn filename(&self) -> String {
        format!("{}.tar.gz", self.name)
    }
}

pub(super) fn cache(paths: &dyn Paths) -> PathBuf {
    paths
        .dirs()
        .data
        .join("runtime")
        .join("whisper")
        .join(&PINS.build)
}

pub(super) fn download_bytes(cache: &Path) -> u64 {
    let Some(engine) = artifact() else { return 0 };
    missing_bytes(&cache.join(&PINS.model.name), PINS.model.bytes)
        + missing_bytes(&cache.join(engine.filename()), engine.bytes)
}

fn missing_bytes(path: &Path, expected: u64) -> u64 {
    if path
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() == expected)
    {
        0
    } else {
        expected
    }
}

pub(super) async fn transcribe(
    paths: &dyn Paths,
    directory: &Path,
    tracks: &[Track],
) -> Result<Vec<Segment>, Failure> {
    let artifact = artifact().ok_or(Failure::Engine)?;
    let cache = cache(paths);
    let cache_parent = cache.parent().ok_or(Failure::Storage)?;
    paths
        .ensure_private_dir(cache_parent)
        .map_err(|_| Failure::Storage)?;
    paths
        .ensure_private_dir(&cache)
        .map_err(|_| Failure::Storage)?;
    let work = directory.join("work");
    paths
        .ensure_private_dir(&work)
        .map_err(|_| Failure::Storage)?;
    let archive = cache.join(artifact.filename());
    let model = cache.join(&PINS.model.name);
    let bytes = artifact_bytes(
        paths,
        &archive,
        &work,
        &format!(
            "https://github.com/ggml-org/whisper.cpp/releases/download/{}/{}",
            PINS.build,
            artifact.filename()
        ),
        artifact.bytes,
        &artifact.sha256,
    )
    .await?;
    // The model is checked on every job, even when the download cache is warm.
    drop(
        artifact_bytes(
            paths,
            &model,
            &work,
            &format!(
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/{}/{}",
                PINS.model_revision, PINS.model.name
            ),
            PINS.model.bytes,
            &PINS.model.sha256,
        )
        .await?,
    );
    tar::Archive::new(GzDecoder::new(bytes.as_slice()))
        .unpack(&work)
        .map_err(|_| Failure::Engine)?;
    let engine = work.join(&artifact.name).join("whisper-cli");
    let mut segments = Vec::new();
    for (track_number, track) in tracks.iter().enumerate() {
        let mut track_segments = run_track(&engine, &model, &work, track).await?;
        if segments.len() + track_segments.len() > MAX_SEGMENTS {
            return Err(Failure::Engine);
        }
        for segment in &mut track_segments {
            segment.track = track_number;
        }
        segments.append(&mut track_segments);
    }
    // Exported tracks share time zero. Preserve overlaps and stable ties.
    segments.sort_by_key(|segment| (segment.start_ms, segment.track, segment.end_ms));
    Ok(segments)
}

async fn artifact_bytes(
    paths: &dyn Paths,
    target: &Path,
    work: &Path,
    url: &str,
    size: u64,
    hash: &str,
) -> Result<Vec<u8>, Failure> {
    if let Ok(bytes) = files::read_limited(target, size)
        && valid(&bytes, size, hash)
    {
        return Ok(bytes);
    }
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|hop| {
            let url = hop.url();
            if hop.previous().len() < 6
                && url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                            | "huggingface.co"
                            | "us.aws.cdn.hf.co"
                            | "eu.aws.cdn.hf.co"
                            | "cas-bridge.xethub.hf.co"
                            | "cdn-lfs.huggingface.co"
                            | "cdn-lfs-us-1.huggingface.co"
                    )
                )
            {
                hop.follow()
            } else {
                hop.error("unexpected speech artifact redirect")
            }
        }))
        .no_proxy()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| Failure::Download)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| Failure::Download)?;
    let mut bytes = Vec::with_capacity(size as usize);
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Download)? {
        if bytes.len() + chunk.len() > size as usize {
            return Err(Failure::Download);
        }
        bytes.extend_from_slice(&chunk);
    }
    if !valid(&bytes, size, hash) {
        return Err(Failure::Download);
    }
    let temporary = work.join(format!("download-{}", Uuid::now_v7()));
    let mut file = paths
        .create_private_file(&temporary)
        .map_err(|_| Failure::Storage)?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| Failure::Storage)?;
    drop(file);
    fs::rename(&temporary, target).map_err(|_| Failure::Storage)?;
    Ok(bytes)
}

fn valid(bytes: &[u8], size: u64, hash: &str) -> bool {
    bytes.len() as u64 == size && sha256_hex(bytes) == hash
}

async fn run_track(
    engine: &Path,
    model: &Path,
    work: &Path,
    track: &Track,
) -> Result<Vec<Segment>, Failure> {
    let prefix = work.join("recognition");
    let output = prefix.with_extension("json");
    let threads = std::thread::available_parallelism().map_or(1, |workers| workers.get().min(4));
    let status = Command::new(engine)
        .env_clear()
        .current_dir(work)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "--no-gpu",
            "--language",
            "auto",
            "--output-json",
            "--max-len",
            "300",
        ])
        .arg("--threads")
        .arg(threads.to_string())
        .arg("--model")
        .arg(model)
        .arg("--output-file")
        .arg(&prefix)
        .arg("--file")
        .arg(&track.path)
        .status()
        .await
        .map_err(|_| Failure::Engine)?;
    if !status.success() {
        return Err(Failure::Engine);
    }
    let bytes = files::read_limited(&output, MAX_OUTPUT).map_err(|_| Failure::Engine)?;
    let segments = read_segments(&bytes, track.speaker.as_ref(), track.duration_ms)?;
    files::remove_file(&output).map_err(|_| Failure::Storage)?;
    Ok(segments)
}

#[derive(Deserialize)]
struct Output {
    transcription: Vec<WhisperSegment>,
}

#[derive(Deserialize)]
struct WhisperSegment {
    offsets: Offsets,
    text: String,
}

#[derive(Deserialize)]
struct Offsets {
    from: u64,
    to: u64,
}

pub(super) fn read_segments(
    json: &[u8],
    speaker: Option<&Speaker>,
    duration_ms: u64,
) -> Result<Vec<Segment>, Failure> {
    let output: Output = serde_json::from_slice(json).map_err(|_| Failure::Engine)?;
    if output.transcription.len() > MAX_SEGMENTS {
        return Err(Failure::Engine);
    }
    let mut segments = Vec::new();
    for line in output.transcription {
        let text = line.text.trim();
        let start_ms = line.offsets.from;
        let end_ms = line.offsets.to.min(duration_ms);
        if line.offsets.to < start_ms || text.chars().count() > 500 {
            return Err(Failure::Engine);
        }
        if !text.is_empty() && end_ms > start_ms {
            segments.push(Segment {
                track: 0,
                speaker: speaker.cloned(),
                start_ms,
                end_ms,
                text: text.into(),
            });
        }
    }
    Ok(segments)
}
