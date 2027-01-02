//! Connection-owned speech jobs and the owner-managed, shared voice pack.

mod helper;
mod pack;
mod text;

use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use ade_platform::{Environment, LaunchSpec, Paths, PipedStdio, ProcessTree, Signal};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, OwnedRwLockReadGuard, RwLock, mpsc};
use uuid::Uuid;

use crate::{
    events::ConnectionId,
    ipc::{error, internal},
    runtime_packages::{Failure, InstallPhase},
    supervisor::Service,
    wire::{
        common::{Error, ErrorCode, Principal},
        events::StreamData,
        speech::{Job, JobEvent, JobState, Language, Reply},
    },
};

use helper::{MAX_REQUEST, MAX_WAV};
use pack::{Installed, LICENCE, LICENCE_REVISION, LICENCE_URL, Pack, VOICE};

pub(crate) const MAX_REPLY_BYTES: usize = 96_000;
const NEXT_BOUND: Duration = Duration::from_secs(90);
const SENTENCE_BOUND: Duration = Duration::from_secs(30);
const CHUNK_BYTES: usize = 65_536;

type Refusal = Error<ErrorCode>;

pub fn helper_main(args: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    helper::main(args)
}

pub(crate) struct Speech {
    pack: Pack,
    deleting: Mutex<()>,
    pack_users: Arc<RwLock<()>>,
    jobs: Mutex<HashMap<ConnectionId, Arc<Playback>>>,
    cpu: Arc<tokio::sync::Semaphore>,
}

impl Speech {
    pub(crate) fn new(paths: Arc<dyn Paths>) -> Self {
        Self {
            pack: Pack::new(paths),
            deleting: Mutex::new(()),
            pack_users: Arc::new(RwLock::new(())),
            jobs: Mutex::new(HashMap::new()),
            cpu: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    pub(crate) fn state(&self) -> Value {
        let bytes = self.pack.bytes();
        let progress = self.pack.progress();
        let ready = self.pack.ready().is_some();
        let status = match (
            bytes,
            ready,
            progress.as_ref().map(|progress| progress.phase),
        ) {
            (None, _, _) => "unavailable",
            (_, true, _) => "installed",
            (_, false, Some(InstallPhase::Downloading)) => "downloading",
            (_, false, Some(InstallPhase::Verifying)) => "verifying",
            (_, false, Some(InstallPhase::Extracting | InstallPhase::Publishing)) => "installing",
            (_, false, Some(InstallPhase::Cancelling)) => "cancelling",
            (_, false, Some(InstallPhase::Cancelled)) => "cancelled",
            (_, false, Some(InstallPhase::Failed)) => "failed",
            _ => "missing",
        };
        let downloaded = if ready {
            bytes.unwrap_or_default()
        } else {
            progress.map_or(0, |progress| progress.downloaded_bytes)
        };
        let rows = [Language::Ru, Language::En].map(|language| {
            json!({
                "language": language,
                "voice": VOICE,
                "download_bytes": bytes.unwrap_or_default(),
                "downloaded_bytes": downloaded,
                "status": status,
                "licence": LICENCE,
                "licence_url": LICENCE_URL,
                "licence_revision": LICENCE_REVISION,
            })
        });
        json!({ "rows": rows })
    }

    pub(crate) fn download(&self, voice: &str, licence: &str) -> Result<Value, Refusal> {
        exact_voice(voice)?;
        let _admission = self
            .deleting
            .try_lock()
            .map_err(|_| install_error(Failure::Busy))?;
        self.pack
            .download(&tokio::runtime::Handle::current(), licence)
            .map_err(install_error)?;
        Ok(self.state())
    }

    pub(crate) fn cancel_download(&self, voice: &str) -> Result<Value, Refusal> {
        exact_voice(voice)?;
        self.pack.cancel();
        Ok(self.state())
    }

    pub(crate) fn delete(&self, service: &Service, voice: &str) -> Result<Value, Refusal> {
        exact_voice(voice)?;
        let _admission = self.deleting.lock().expect("speech deletion");
        {
            let mut jobs = self.jobs.lock().expect("speech jobs");
            jobs.retain(|connection, job| {
                if job.reply.is_none() {
                    return true;
                }
                job.cancel(service, *connection);
                false
            });
        }
        // Stopped and replaced jobs still own their pack lease while a blocking
        // render or helper shutdown is in flight.
        let _drained = tokio::runtime::Handle::current()
            .block_on(async { tokio::time::timeout(SENTENCE_BOUND, self.pack_users.write()).await })
            .map_err(|_| install_error(Failure::Busy))?;
        self.pack.delete().map_err(install_error)?;
        Ok(self.state())
    }

    pub(crate) fn speak(
        &self,
        service: &Arc<Service>,
        connection: ConnectionId,
        principal: &Principal,
        reply: &Reply,
        text: &str,
        language: Option<Language>,
    ) -> Result<Job, Refusal> {
        let sentences =
            text::prepare(text, language.unwrap_or(Language::En)).map_err(|rejection| {
                match rejection {
                    text::Rejection::Empty => conflict("text_empty"),
                    text::Rejection::TooLong => conflict("reply_too_long"),
                }
            })?;
        let _admission = self
            .deleting
            .try_lock()
            .map_err(|_| install_error(Failure::Busy))?;
        let jobs = self.jobs.lock().expect("speech jobs");
        let Some(pack) = self.pack.ready() else {
            return Err(error(
                ErrorCode::Conflict,
                "Download the voice on the computer",
                false,
                json!({
                    "reason": if self.pack.bytes().is_some() { "voice_not_installed" } else { "helper_unavailable" },
                    "language": sentences[0].language,
                    "voice": VOICE,
                    "download_bytes": self.pack.bytes(),
                }),
            ));
        };
        let lease = self
            .pack_users
            .clone()
            .try_read_owned()
            .map_err(|_| install_error(Failure::Busy))?;
        self.begin(
            service,
            jobs,
            (connection, principal),
            Some(reply.clone()),
            Source::Synthesis(pack, sentences, lease),
        )
    }

    pub(crate) fn preview(
        &self,
        service: &Arc<Service>,
        connection: ConnectionId,
        principal: &Principal,
        voice: &str,
        language: Language,
    ) -> Result<Job, Refusal> {
        exact_voice(voice)?;
        let jobs = self.jobs.lock().expect("speech jobs");
        self.begin(
            service,
            jobs,
            (connection, principal),
            None,
            Source::Preview(language),
        )
    }

    fn begin(
        &self,
        service: &Arc<Service>,
        mut jobs: std::sync::MutexGuard<'_, HashMap<ConnectionId, Arc<Playback>>>,
        (connection, principal): (ConnectionId, &Principal),
        reply: Option<Reply>,
        source: Source,
    ) -> Result<Job, Refusal> {
        let stream_id = service
            .hub
            .allocate_stream(connection)
            .ok_or_else(internal)?;
        let job_id = Uuid::now_v7();
        let (next, receiver) = mpsc::channel(1);
        let job = Arc::new(Playback {
            id: job_id,
            stream: stream_id,
            reply,
            next,
            cancelled: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            changed: Notify::new(),
        });
        if let Some(previous) = jobs.insert(connection, job.clone()) {
            previous.cancel(service, connection);
        }
        let service = service.clone();
        let principal = principal.clone();
        let cpu = self.cpu.clone();
        tokio::spawn(async move {
            let outcome = job
                .run(&service, &principal, connection, cpu, receiver, source)
                .await;
            let _jobs = service.speech.jobs.lock().expect("speech jobs");
            job.finished.store(true, Ordering::Release);
            if job.cancelled.load(Ordering::Acquire) || !service.lan.fence.allows(&principal) {
                return;
            }
            let state = if outcome.is_ok() {
                JobState::Done
            } else {
                JobState::Failed
            };
            job.event(&service, connection, state, None, outcome.err());
        });
        Ok(Job { job_id, stream_id })
    }

    pub(crate) fn next(&self, connection: ConnectionId, id: Uuid) -> Result<(), Refusal> {
        let jobs = self.jobs.lock().expect("speech jobs");
        let job = jobs
            .get(&connection)
            .filter(|job| job.id == id)
            .ok_or_else(|| conflict("job_unavailable"))?;
        if !job.finished.load(Ordering::Acquire)
            && job
                .pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            && job.next.try_send(()).is_err()
        {
            job.pending.store(false, Ordering::Release);
        }
        Ok(())
    }

    pub(crate) fn stop(&self, service: &Service, connection: ConnectionId, id: Option<Uuid>) {
        let mut jobs = self.jobs.lock().expect("speech jobs");
        if jobs
            .get(&connection)
            .is_some_and(|job| id.is_none_or(|id| job.id == id))
            && let Some(job) = jobs.remove(&connection)
        {
            job.cancel(service, connection);
        }
    }
}

enum Source {
    Preview(Language),
    Synthesis(Installed, Vec<text::Sentence>, OwnedRwLockReadGuard<()>),
}

struct Playback {
    id: Uuid,
    stream: u32,
    reply: Option<Reply>,
    next: mpsc::Sender<()>,
    cancelled: AtomicBool,
    pending: AtomicBool,
    finished: AtomicBool,
    changed: Notify,
}

impl Playback {
    fn cancel(&self, service: &Service, connection: ConnectionId) {
        self.cancelled.store(true, Ordering::Release);
        self.changed.notify_one();
        if !self.finished.swap(true, Ordering::AcqRel) {
            service.hub.discard_stream(connection, self.stream);
            self.event(service, connection, JobState::Cancelled, None, None);
        }
    }

    fn event(
        &self,
        service: &Service,
        connection: ConnectionId,
        state: JobState,
        bytes: Option<usize>,
        reason: Option<&str>,
    ) {
        service.hub.stream_event(
            connection,
            self.stream,
            StreamData::Speech(JobEvent {
                job_id: self.id,
                state,
                bytes,
                reason: reason.map(str::to_owned),
            }),
        );
    }

    fn active(&self, service: &Service, principal: &Principal) -> bool {
        service.lan.fence.allows(principal) && self.current(service)
    }

    fn current(&self, service: &Service) -> bool {
        !self.cancelled.load(Ordering::Acquire)
            && self.reply.as_ref().is_none_or(|reply| {
                let Some(store) = service.store_handle() else {
                    return false;
                };
                let store = store.lock().expect("store poisoned");
                store
                    .terminal(&reply.terminal_id)
                    .ok()
                    .flatten()
                    .is_some_and(|tab| {
                        tab.closed_at.is_none() && tab.generation == reply.generation
                    })
                    && store
                        .claude_generation(&reply.terminal_id, reply.generation)
                        .ok()
                        .flatten()
                        .is_some_and(|generation| {
                            generation.binding.session.verification
                                == crate::wire::agents::AdapterVerification::Verified
                                && generation.binding.session.id.as_deref()
                                    == Some(&reply.session_id)
                                && generation.profile.current()
                        })
            })
    }

    async fn run(
        &self,
        service: &Service,
        principal: &Principal,
        connection: ConnectionId,
        cpu: Arc<tokio::sync::Semaphore>,
        mut receiver: mpsc::Receiver<()>,
        source: Source,
    ) -> Result<(), &'static str> {
        let mut sequence = 0;
        match source {
            Source::Preview(language) => {
                self.wait_next(&mut receiver).await?;
                if !self.active(service, principal) {
                    return Err("reply_unavailable");
                }
                self.event(service, connection, JobState::Preparing, None, None);
                let bytes = tokio::select! {
                    _ = self.changed.notified() => return Err("reply_unavailable"),
                    result = preview(language) => result?,
                };
                self.send_audio(service, principal, connection, &mut sequence, &bytes)?;
            }
            Source::Synthesis(pack, sentences, _pack_lease) => {
                let mut process = None;
                let mut first_pack = Some(pack);
                let result = async {
                    for sentence in sentences {
                        self.wait_next(&mut receiver).await?;
                        if !self.active(service, principal) {
                            return Err("reply_unavailable");
                        }
                        self.event(service, connection, JobState::Preparing, None, None);
                        let permit = tokio::select! {
                            biased;
                            _ = self.changed.notified() => return Err("reply_unavailable"),
                            result = tokio::time::timeout(SENTENCE_BOUND, cpu.acquire()) =>
                                result.map_err(|_| "timeout")?.map_err(|_| "helper_unavailable")?,
                        };
                        if let Some(pack) = first_pack.take() {
                            let platform = service.platform.clone();
                            process = Some(
                                tokio::task::spawn_blocking(move || {
                                    Process::spawn(&platform, pack)
                                })
                                .await
                                .map_err(|_| "helper_failed")??,
                            );
                        }
                        if !self.active(service, principal) {
                            return Err("reply_unavailable");
                        }
                        let child = process.take().ok_or("helper_unavailable")?;
                        let (child, bytes) = self.render(child, sentence).await?;
                        process = Some(child);
                        drop(permit);
                        self.send_audio(service, principal, connection, &mut sequence, &bytes)?;
                    }
                    Ok(())
                }
                .await;
                if let Some(child) = process {
                    tokio::task::spawn_blocking(move || drop(child))
                        .await
                        .map_err(|_| "helper_failed")?;
                }
                result?;
            }
        }
        Ok(())
    }

    async fn render(
        &self,
        mut child: Process,
        sentence: text::Sentence,
    ) -> Result<(Process, Vec<u8>), &'static str> {
        let tree = child.tree.clone();
        let mut render = tokio::task::spawn_blocking(move || {
            let audio = child.render(sentence)?;
            Ok::<_, &'static str>((child, audio))
        });
        let reason = tokio::select! {
            biased;
            _ = self.changed.notified() => "reply_unavailable",
            result = tokio::time::timeout(SENTENCE_BOUND, &mut render) => match result {
                Ok(result) => return result.map_err(|_| "helper_failed")?,
                Err(_) => "timeout",
            },
        };
        let _ = tree.signal(Signal::Kill);
        // Observe completion even on cancellation. Dropping a JoinHandle would
        // leave the render running while deletion removes its working directory.
        if let Ok(Ok((child, _))) = render.await {
            tokio::task::spawn_blocking(move || drop(child))
                .await
                .map_err(|_| "helper_failed")?;
        }
        Err(reason)
    }

    async fn wait_next(&self, receiver: &mut mpsc::Receiver<()>) -> Result<(), &'static str> {
        tokio::select! {
            biased;
            _ = self.changed.notified() => Err("reply_unavailable"),
            result = tokio::time::timeout(NEXT_BOUND, receiver.recv()) =>
                result.map_err(|_| "timeout")?.ok_or("reply_unavailable"),
        }
    }

    fn send_audio(
        &self,
        service: &Service,
        principal: &Principal,
        connection: ConnectionId,
        sequence: &mut u64,
        bytes: &[u8],
    ) -> Result<(), &'static str> {
        // Stop and replacement use the same lock as this append. If Stop won,
        // no frame is queued. If this append won, Stop removes its queued frames.
        let _jobs = service.speech.jobs.lock().expect("speech jobs");
        if !self.current(service) {
            return Err("reply_unavailable");
        }
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| "reply_unavailable")?;
        self.pending.store(false, Ordering::Release);
        self.event(
            service,
            connection,
            JobState::Streaming,
            Some(bytes.len()),
            None,
        );
        for chunk in bytes.chunks(CHUNK_BYTES) {
            let mut frame = Vec::with_capacity(16 + chunk.len());
            frame.extend([1, 0, 0, 0]);
            frame.extend(self.stream.to_be_bytes());
            frame.extend(sequence.to_be_bytes());
            frame.extend_from_slice(chunk);
            service.hub.stream_binary(connection, self.stream, frame);
            *sequence += chunk.len() as u64;
        }
        Ok(())
    }
}

struct Process {
    tree: Arc<dyn ProcessTree>,
    input: Box<dyn Write + Send>,
    output: Box<dyn Read + Send>,
}

impl Process {
    fn spawn(platform: &ade_platform::Platform, pack: Installed) -> Result<Self, &'static str> {
        let env = runtime_environment(&pack.library);
        let spec = LaunchSpec {
            program: ade_platform::own_exe()
                .map_err(|_| "helper_unavailable")?
                .into(),
            args: vec!["--speech-helper".into(), pack.library.into_os_string()],
            cwd: pack.model,
            env,
            tag: format!("speech-{}", Uuid::now_v7()),
            sandbox: None,
        };
        let child = platform
            .processes
            .spawn_piped(
                &spec,
                PipedStdio {
                    stdin: true,
                    stdout: true,
                    stderr: false,
                },
            )
            .map_err(|_| "helper_unavailable")?;
        let (Some(input), Some(output)) = (child.stdin, child.stdout) else {
            let _ = child.tree.signal(Signal::Kill);
            let _ = child.tree.wait(Duration::from_secs(2));
            return Err("helper_unavailable");
        };
        Ok(Self {
            tree: child.tree.into(),
            input,
            output,
        })
    }

    fn render(&mut self, sentence: text::Sentence) -> Result<Vec<u8>, &'static str> {
        let input = sentence.text.as_bytes();
        if input.is_empty() || input.len() > MAX_REQUEST {
            return Err("reply_too_long");
        }
        let language = match sentence.language {
            Language::En => 0,
            Language::Ru => 1,
        };
        let length = (input.len() as u16).to_be_bytes();
        let failed = |_| "helper_failed";
        self.input
            .write_all(&[language, length[0], length[1]])
            .map_err(failed)?;
        self.input.write_all(input).map_err(failed)?;
        self.input.flush().map_err(failed)?;
        let mut length = [0; 4];
        self.output.read_exact(&mut length).map_err(failed)?;
        let length = u32::from_be_bytes(length) as usize;
        if !(44..=MAX_WAV).contains(&length) {
            return Err("helper_failed");
        }
        let mut data = vec![0; length];
        self.output.read_exact(&mut data).map_err(failed)?;
        Ok(data)
    }
}

fn runtime_environment(library: &std::path::Path) -> Environment {
    let mut env = Environment::new();
    if ade_platform::host_os() == ade_platform::HostOs::Linux
        && let Some(dir) = library.parent()
    {
        env.set("LD_LIBRARY_PATH", dir.as_os_str());
    }
    env
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.tree.signal(Signal::Kill);
        let _ = self.tree.wait(Duration::from_secs(2));
    }
}

async fn preview(language: Language) -> Result<Vec<u8>, &'static str> {
    let (lang, size, digest) = match language {
        Language::Ru => (
            "ru",
            12_505,
            "8be6cd708cbd9831e13cb354d6f76690ea06e5f744a3b81989f49cded8efa4bd",
        ),
        Language::En => (
            "en",
            12_293,
            "4686984523cdc7c9d27a4a2146a1d5cfbcbb4656090d51c7d2f5a73e9c5e8b96",
        ),
    };
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "preview_unavailable")?;
    let url = format!(
        "https://k2-fsa.github.io/sherpa/onnx/tts/all/supertonic/v3/mp3/{lang}/sid-5-{lang}-0.mp3"
    );
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "preview_unavailable")?;
    if !response.status().is_success() || response.content_length() != Some(size) {
        return Err("preview_unavailable");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "preview_unavailable")? {
        if bytes.len() + chunk.len() > size as usize {
            return Err("preview_unavailable");
        }
        bytes.extend_from_slice(&chunk);
    }
    (bytes.len() == size as usize && hex::encode(Sha256::digest(&bytes)) == digest)
        .then_some(bytes)
        .ok_or("preview_unavailable")
}

fn exact_voice(voice: &str) -> Result<(), Refusal> {
    if voice == VOICE {
        Ok(())
    } else {
        Err(conflict("voice_unavailable"))
    }
}

fn install_error(failure: Failure) -> Refusal {
    conflict(match failure {
        Failure::Unqualified => "helper_unavailable",
        Failure::Busy => "download_busy",
        Failure::InvalidPin => "licence_required",
        _ => "install_failed",
    })
}

pub(crate) fn conflict(reason: &'static str) -> Refusal {
    error(
        ErrorCode::Conflict,
        "Speech unavailable",
        false,
        json!({ "reason": reason }),
    )
}
