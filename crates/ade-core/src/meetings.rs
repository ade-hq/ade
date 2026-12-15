//! Private meeting records and a single cancellable CPU import job on the owner's host.

mod audio;
mod engine;
mod files;
mod requests;
#[cfg(test)]
mod tests;

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use ade_platform::Paths;
use serde::{Deserialize, Serialize};
use tokio::{
    runtime::Handle,
    sync::{Notify, watch},
    time::Instant,
};
use uuid::Uuid;

use crate::wire::meetings::{Import, Remove, RemoveTarget, Selection};
use files::{read_json, remove_dir, remove_file, replace_json};
use requests::{List, View};

const MAX_MEETINGS: usize = 100;
const MAX_TRACKS: usize = 8;
const MAX_SEGMENTS: usize = 12_000;
const PAGE: usize = 60;
const JOB_LIMIT: Duration = Duration::from_secs(45 * 60);
const RECORD: &str = "meeting.json";
const TRANSCRIPT: &str = "transcript.json";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Importing,
    Processing,
    Failed,
    Ready,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Source {
    Mixed,
    ParticipantTracks,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Failure {
    InvalidAudio,
    Storage,
    Download,
    Engine,
    Timeout,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Speaker {
    pub member_id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Segment {
    track: usize,
    speaker: Option<Speaker>,
    start_ms: u64,
    end_ms: u64,
    text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Meeting {
    id: String,
    title: String,
    date: String,
    source: Source,
    track_count: usize,
    status: Status,
    keep_audio: bool,
    audio_present: bool,
    transcript_present: bool,
    segment_count: usize,
    failure: Option<Failure>,
}

struct Track {
    path: PathBuf,
    duration_ms: u64,
    speaker: Option<Speaker>,
}

#[derive(Debug)]
enum Refusal {
    Invalid(&'static str),
    Busy,
    Missing,
    Storage,
    Full,
    Unsupported,
}

impl From<io::Error> for Refusal {
    fn from(cause: io::Error) -> Self {
        match cause.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            _ => Self::Storage,
        }
    }
}

struct Active {
    directory: PathBuf,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    active: Option<Active>,
    stopping: bool,
}

#[derive(Clone)]
pub(crate) struct Meetings {
    paths: Arc<dyn Paths>,
    state: Arc<Mutex<State>>,
    idle: Arc<Notify>,
}

impl Meetings {
    pub(crate) fn new(paths: Arc<dyn Paths>) -> Self {
        Self {
            paths,
            state: Arc::default(),
            idle: Arc::default(),
        }
    }

    pub(crate) fn stop(&self) {
        let mut state = self.state.lock().expect("meeting state poisoned");
        state.stopping = true;
        if let Some(active) = &state.active {
            active.cancel.send_replace(true);
        }
    }

    pub(crate) async fn wait_idle(&self) {
        loop {
            let idle = self.idle.notified();
            if self
                .state
                .lock()
                .expect("meeting state poisoned")
                .active
                .is_none()
            {
                return;
            }
            idle.await;
        }
    }

    /// Remove unfinished private copies from an interrupted job on core startup.
    pub(crate) fn recover(&self) -> io::Result<()> {
        let state = self.state.lock().expect("meeting state poisoned");
        let root = self.paths.dirs().data.join("meetings");
        for project in files::directories(&root)? {
            if Uuid::parse_str(&project.file_name().unwrap_or_default().to_string_lossy()).is_ok() {
                self.records(&project, &state)?;
            }
        }
        Ok(())
    }

    fn project(&self, project: &str) -> PathBuf {
        self.paths.dirs().data.join("meetings").join(project)
    }

    fn records(&self, project: &Path, state: &State) -> io::Result<Vec<Meeting>> {
        let mut records = Vec::new();
        for directory in files::directories(project)? {
            let name = directory.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with(".deleting-") {
                remove_dir(&directory)?;
            } else if Uuid::parse_str(&name).is_ok() {
                if !directory.join(RECORD).exists() {
                    // The core exited between creating the directory and committing its record.
                    remove_dir(&directory)?;
                    continue;
                }
                records.push(self.record(&directory, state)?);
            }
        }
        records.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.id.cmp(&a.id)));
        Ok(records)
    }

    fn record(&self, directory: &Path, state: &State) -> io::Result<Meeting> {
        let mut record: Meeting = read_json(&directory.join(RECORD), 8_192)?;
        if state
            .active
            .as_ref()
            .is_some_and(|active| active.directory == directory)
        {
            return Ok(record);
        }
        files::remove_temporaries(directory)?;
        if matches!(record.status, Status::Importing | Status::Processing) {
            self.fail(directory, &mut record, Failure::Interrupted)?;
        } else {
            // A delete may have reached the filesystem immediately before shutdown.
            record.audio_present &= directory.join("audio").is_dir();
            record.transcript_present &= directory.join(TRANSCRIPT).is_file();
            if !record.transcript_present {
                record.segment_count = 0;
            }
        }
        Ok(record)
    }

    fn list(&self, project: &str, roster: Vec<Speaker>) -> Result<List, Refusal> {
        let state = self.state.lock().expect("meeting state poisoned");
        let cache = engine::cache(&*self.paths);
        Ok(List {
            meetings: self.records(&self.project(project), &state)?,
            roster,
            supported: engine::artifact().is_some(),
            importing: state.active.is_some(),
            download_bytes: engine::download_bytes(&cache),
        })
    }

    fn view(&self, selection: &Selection) -> Result<View, Refusal> {
        let state = self.state.lock().expect("meeting state poisoned");
        let directory = self
            .project(&selection.project_id)
            .join(&selection.meeting_id);
        let meeting = self.record(&directory, &state)?;
        let segments = if meeting.transcript_present {
            let all: Vec<Segment> = read_json(&directory.join(TRANSCRIPT), 64 * 1024 * 1024)?;
            all.into_iter()
                .skip(selection.offset)
                .take(PAGE)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let next = selection.offset.saturating_add(segments.len());
        let next_offset = (next < meeting.segment_count).then_some(next);
        Ok(View {
            meeting,
            segments,
            next_offset,
        })
    }

    fn start(
        &self,
        runtime: &Handle,
        import: &Import,
        roster: &[Speaker],
    ) -> Result<Meeting, Refusal> {
        let speakers = validate_import(import, roster)?;
        let mut state = self.state.lock().expect("meeting state poisoned");
        let project = self.project(&import.project_id);
        let directory = project.join(&import.meeting_id);
        // The window retries the same id if an admitted reply was lost.
        if directory.join(RECORD).is_file() {
            return self.record(&directory, &state).map_err(Refusal::from);
        }
        if state.stopping || state.active.is_some() {
            return Err(Refusal::Busy);
        }
        if engine::artifact().is_none() {
            return Err(Refusal::Unsupported);
        }
        if self.records(&project, &state)?.len() >= MAX_MEETINGS {
            return Err(Refusal::Full);
        }
        let record = Meeting {
            id: import.meeting_id.clone(),
            title: import.title.trim().into(),
            date: import.date.clone(),
            source: if speakers.iter().any(Option::is_some) {
                Source::ParticipantTracks
            } else {
                Source::Mixed
            },
            track_count: speakers.len(),
            status: Status::Importing,
            keep_audio: import.keep_audio,
            audio_present: false,
            transcript_present: false,
            segment_count: 0,
            failure: None,
        };
        for private in [
            self.paths.dirs().data.join("meetings").as_path(),
            &project,
            &directory,
        ] {
            self.paths
                .ensure_private_dir(private)
                .map_err(|_| Refusal::Storage)?;
        }
        replace_json(&*self.paths, &directory.join(RECORD), &record)
            .map_err(|_| Refusal::Storage)?;
        let (cancel, signal) = watch::channel(false);
        state.active = Some(Active {
            directory: directory.clone(),
            cancel,
        });
        let store = self.clone();
        let job_record = record.clone();
        let inputs = import
            .tracks
            .iter()
            .map(|track| PathBuf::from(&track.path))
            .zip(speakers)
            .collect();
        runtime.spawn(async move { store.run(directory, job_record, inputs, signal).await });
        Ok(record)
    }

    async fn run(
        self,
        directory: PathBuf,
        mut record: Meeting,
        inputs: Vec<(PathBuf, Option<Speaker>)>,
        mut signal: watch::Receiver<bool>,
    ) {
        let deadline = Instant::now() + JOB_LIMIT;
        let result = self
            .process(&directory, &mut record, inputs, &mut signal, deadline)
            .await;
        let mut state = self.state.lock().expect("meeting state poisoned");
        let result = if *signal.borrow() {
            Err(Failure::Cancelled)
        } else {
            result
        };
        let settled = match result {
            Ok(segments) => self.finish(&directory, &mut record, &segments),
            Err(failure) => self.fail(&directory, &mut record, failure),
        };
        if settled.is_err() {
            let _ = self.fail(&directory, &mut record, Failure::Storage);
        }
        state.active = None;
        self.idle.notify_one();
    }

    async fn process(
        &self,
        directory: &Path,
        record: &mut Meeting,
        inputs: Vec<(PathBuf, Option<Speaker>)>,
        signal: &mut watch::Receiver<bool>,
        deadline: Instant,
    ) -> Result<Vec<Segment>, Failure> {
        let paths = self.paths.clone();
        let staging = directory.join("audio");
        let staging_signal = signal.clone();
        let tracks = tokio::task::spawn_blocking(move || {
            audio::stage(&*paths, &staging, inputs, &staging_signal, deadline)
        })
        .await
        .map_err(|_| Failure::Storage)??;
        record.status = Status::Processing;
        {
            let _state = self.state.lock().expect("meeting state poisoned");
            replace_json(&*self.paths, &directory.join(RECORD), record)
                .map_err(|_| Failure::Storage)?;
        }
        tokio::select! {
            biased;
            _ = signal.wait_for(|cancelled| *cancelled) => Err(Failure::Cancelled),
            result = tokio::time::timeout_at(
                deadline,
                engine::transcribe(&*self.paths, directory, &tracks),
            ) => result.map_err(|_| Failure::Timeout)?,
        }
    }

    fn finish(
        &self,
        directory: &Path,
        record: &mut Meeting,
        segments: &[Segment],
    ) -> io::Result<()> {
        remove_dir(&directory.join("work"))?;
        replace_json(&*self.paths, &directory.join(TRANSCRIPT), segments)?;
        complete_audio(directory, record.keep_audio)?;
        record.status = Status::Ready;
        record.audio_present = record.keep_audio;
        record.transcript_present = true;
        record.segment_count = segments.len();
        replace_json(&*self.paths, &directory.join(RECORD), record)
    }

    fn fail(&self, directory: &Path, record: &mut Meeting, failure: Failure) -> io::Result<()> {
        complete_audio(directory, false)?;
        remove_dir(&directory.join("work"))?;
        remove_file(&directory.join(TRANSCRIPT))?;
        files::remove_temporaries(directory)?;
        record.status = Status::Failed;
        record.audio_present = false;
        record.transcript_present = false;
        record.segment_count = 0;
        record.failure = Some(failure);
        replace_json(&*self.paths, &directory.join(RECORD), record)
    }

    fn cancel(&self, selection: &Selection) -> Result<(), Refusal> {
        let state = self.state.lock().expect("meeting state poisoned");
        let directory = self
            .project(&selection.project_id)
            .join(&selection.meeting_id);
        self.record(&directory, &state)?;
        if let Some(active) = state
            .active
            .as_ref()
            .filter(|active| active.directory == directory)
        {
            active.cancel.send_replace(true);
        }
        Ok(())
    }

    fn delete(&self, remove: &Remove) -> Result<(), Refusal> {
        let state = self.state.lock().expect("meeting state poisoned");
        let project = self.project(&remove.project_id);
        let directory = project.join(&remove.meeting_id);
        if !directory.exists() {
            return Ok(());
        }
        let mut record = self.record(&directory, &state)?;
        if matches!(record.status, Status::Importing | Status::Processing) {
            return Err(Refusal::Busy);
        }
        match remove.target {
            RemoveTarget::Audio => {
                complete_audio(&directory, false)?;
                record.audio_present = false;
                record.keep_audio = false;
            }
            RemoveTarget::Transcript => {
                remove_file(&directory.join(TRANSCRIPT))?;
                record.transcript_present = false;
                record.segment_count = 0;
            }
            RemoveTarget::Meeting => {
                let deleted = project.join(format!(".deleting-{}", record.id));
                fs::rename(&directory, &deleted)?;
                return remove_dir(&deleted).map_err(Refusal::from);
            }
        }
        replace_json(&*self.paths, &directory.join(RECORD), &record)?;
        Ok(())
    }
}

fn validate_import(import: &Import, roster: &[Speaker]) -> Result<Vec<Option<Speaker>>, Refusal> {
    let title = import.title.trim();
    if title.is_empty() || title.chars().count() > 120 || title.chars().any(char::is_control) {
        return Err(Refusal::Invalid("title"));
    }
    if import.date.len() != 10
        || !chrono::NaiveDate::parse_from_str(&import.date, "%Y-%m-%d")
            .is_ok_and(|date| date.format("%Y-%m-%d").to_string() == import.date)
    {
        return Err(Refusal::Invalid("date"));
    }
    if !import.consent {
        return Err(Refusal::Invalid("consent"));
    }
    if import.tracks.is_empty() || import.tracks.len() > MAX_TRACKS {
        return Err(Refusal::Invalid("track_count"));
    }
    let mut paths = std::collections::HashSet::new();
    let mut members = std::collections::HashSet::new();
    import
        .tracks
        .iter()
        .map(|input| {
            let path = Path::new(&input.path);
            if !path.is_absolute()
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                || !paths.insert(path)
            {
                return Err(Refusal::Invalid("audio_path"));
            }
            match input.member_id.as_deref() {
                None if import.tracks.len() == 1 => Ok(None),
                Some(id) if members.insert(id) => roster
                    .iter()
                    .find(|speaker| speaker.member_id == id)
                    .cloned()
                    .map(Some)
                    .ok_or(Refusal::Invalid("roster")),
                _ => Err(Refusal::Invalid("roster")),
            }
        })
        .collect()
}

fn complete_audio(directory: &Path, keep_audio: bool) -> io::Result<()> {
    if !keep_audio {
        remove_dir(&directory.join("audio"))?;
    }
    Ok(())
}
