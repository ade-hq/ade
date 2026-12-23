use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, LazyLock},
    time::Duration,
};

use crate::homes::hashing::hex;
use ade_platform::{Paths, open_regular_nofollow};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use uuid::Uuid;

use super::{Failure, MAX_SEGMENTS, Segment, Speaker, Track, files, job::Job};

#[cfg(test)]
mod tests;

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
    paths: &Arc<dyn Paths>,
    directory: &Path,
    tracks: &[Track],
    job: &Job,
) -> Result<Vec<Segment>, Failure> {
    let artifact = artifact().ok_or(Failure::Engine)?;
    let cache = cache(&**paths);
    let work = directory.join("work");
    let dirs = [
        cache.parent().ok_or(Failure::Storage)?.to_owned(),
        cache.clone(),
        work.clone(),
    ];
    let private_paths = paths.clone();
    tokio::task::spawn_blocking(move || {
        dirs.iter()
            .try_for_each(|dir| private_paths.ensure_private_dir(dir))
    })
    .await
    .map_err(|_| Failure::Storage)?
    .map_err(|_| Failure::Storage)?;
    let archive = cache.join(artifact.filename());
    let model = cache.join(&PINS.model.name);
    let bytes = artifact_bytes(
        paths,
        archive,
        &work,
        &format!(
            "https://github.com/ggml-org/whisper.cpp/releases/download/{}/{}",
            PINS.build,
            artifact.filename()
        ),
        artifact,
        job,
    )
    .await?;
    // The model is checked on every job, even when the download cache is warm.
    drop(
        artifact_bytes(
            paths,
            model.clone(),
            &work,
            &format!(
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/{}/{}",
                PINS.model_revision, PINS.model.name
            ),
            &PINS.model,
            job,
        )
        .await?,
    );
    unpack(Cursor::new(bytes), work.clone(), job.clone()).await?;
    let engine = work.join(&artifact.name).join("whisper-cli");
    let mut segments = Vec::new();
    for (track_number, track) in tracks.iter().enumerate() {
        let mut track_segments = run_track(&engine, &model, &work, track, job).await?;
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
    paths: &Arc<dyn Paths>,
    target: PathBuf,
    work: &Path,
    url: &str,
    artifact: &'static Artifact,
    job: &Job,
) -> Result<Vec<u8>, Failure> {
    let cached_path = target.clone();
    let cached_job = job.clone();
    let cached = tokio::task::spawn_blocking(move || {
        let bytes = open_regular_nofollow(&cached_path)
            .and_then(|file| files::read_bounded(cached_job.io(file), artifact.bytes));
        cached_job.check()?;
        if let Ok(bytes) = bytes
            && valid(&bytes, artifact, &cached_job)?
        {
            return Ok(Some(bytes));
        }
        Ok::<_, Failure>(None)
    })
    .await
    .map_err(|_| Failure::Storage)??;
    if let Some(bytes) = cached {
        return Ok(bytes);
    }
    let bytes = job.while_active(download(url, artifact.bytes)).await?;
    let paths = paths.clone();
    let temporary = work.join(format!("download-{}", Uuid::now_v7()));
    let job = job.clone();
    tokio::task::spawn_blocking(move || {
        if !valid(&bytes, artifact, &job)? {
            return Err(Failure::Download);
        }
        let mut file = paths
            .create_private_file(&temporary)
            .map_err(|_| Failure::Storage)?;
        let written = job.io(&mut file).write_all(&bytes);
        job.check()?;
        written.map_err(|_| Failure::Storage)?;
        file.sync_all().map_err(|_| Failure::Storage)?;
        job.check()?;
        drop(file);
        fs::rename(&temporary, &target).map_err(|_| Failure::Storage)?;
        Ok(bytes)
    })
    .await
    .map_err(|_| Failure::Storage)?
}

async fn download(url: &str, size: u64) -> Result<Vec<u8>, Failure> {
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|hop| {
            let url = hop.url();
            if hop.previous().len() < 6
                && url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && url.host_str().is_some_and(|host| {
                    matches!(
                        host,
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                            | "huggingface.co"
                    ) || host.ends_with(".hf.co")
                        || host.ends_with(".huggingface.co")
                })
            {
                hop.follow()
            } else {
                hop.error("unexpected speech artifact redirect")
            }
        }))
        .no_proxy()
        .read_timeout(Duration::from_secs(60))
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
    Ok(bytes)
}

fn valid(bytes: &[u8], artifact: &Artifact, job: &Job) -> Result<bool, Failure> {
    if bytes.len() as u64 != artifact.bytes {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    for chunk in bytes.chunks(128 * 1024) {
        job.check()?;
        hash.update(chunk);
    }
    job.check()?;
    Ok(hex(&hash.finalize()) == artifact.sha256)
}

async fn unpack(
    source: impl Read + Send + 'static,
    work: PathBuf,
    job: Job,
) -> Result<(), Failure> {
    tokio::task::spawn_blocking(move || {
        let decoder = GzDecoder::new(job.io(source));
        let result = tar::Archive::new(job.io(decoder)).unpack(work);
        job.check()?;
        result.map_err(|_| Failure::Engine)
    })
    .await
    .map_err(|_| Failure::Engine)?
}

async fn run_track(
    engine: &Path,
    model: &Path,
    work: &Path,
    track: &Track,
    job: &Job,
) -> Result<Vec<Segment>, Failure> {
    let prefix = work.join("recognition");
    let output = prefix.with_extension("json");
    let threads = std::thread::available_parallelism().map_or(1, |workers| workers.get().min(4));
    let mut command = Command::new(engine);
    ade_platform::without_console(command.as_std_mut());
    command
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
        .arg(&track.path);
    job.while_active(async {
        let status = command.status().await.map_err(|_| Failure::Engine)?;
        status.success().then_some(()).ok_or(Failure::Engine)
    })
    .await?;
    let job = job.clone();
    let speaker = track.speaker.clone();
    let duration_ms = track.duration_ms;
    // Await this worker even on cancellation so job cleanup cannot race the read.
    tokio::task::spawn_blocking(move || {
        job.check()?;
        let file = open_regular_nofollow(&output).map_err(|_| Failure::Engine)?;
        let bytes = files::read_bounded(job.io(file), MAX_OUTPUT);
        job.check()?;
        let segments = read_segments(
            &bytes.map_err(|_| Failure::Engine)?,
            speaker.as_ref(),
            duration_ms,
        );
        job.check()?;
        let segments = segments?;
        files::remove_file(&output).map_err(|_| Failure::Storage)?;
        Ok(segments)
    })
    .await
    .map_err(|_| Failure::Engine)?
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
