//! Owned llama.cpp runtime. The wire accepts catalogue names and lifecycle commands.

use std::{
    ffi::OsString,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use ade_platform::{Environment, Platform};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{runtime::Handle, sync::oneshot};
use uuid::Uuid;

use crate::{
    runtime_packages::{
        Failure, InstallJob, InstallProgress, ModelFile, ModelPin, PackagePin, ProcessState,
        StartPackage, Store, Supervisor,
    },
    wire::{
        common::{Error, ErrorCode},
        local_models::{Job, JobKind, JobState, LlamaCommand, Problem, ReviewedModel},
    },
};

use super::{
    MAX_REPLY_BYTES, busy, invalid,
    managed::{LLAMA_SLOT, ManagedView, Transition, llama_pin},
    reviewed,
};

const CONTEXT_TOKENS: u32 = 4096;
const PROBE_LIMIT: usize = 128 * 1024;
const BACKOFF: Duration = Duration::from_millis(100);

static PROFILES: LazyLock<Vec<Profile>> = LazyLock::new(|| {
    reviewed::CATALOGUE
        .models
        .iter()
        .filter_map(Profile::new)
        .collect()
});

struct Profile {
    name: String,
    pin: ModelPin,
    model: String,
    projector: Option<String>,
    context_tokens: u32,
}

impl Profile {
    fn new(entry: &ReviewedModel) -> Option<Self> {
        let mut files = Vec::new();
        for package in entry.packages.iter().filter(|package| !package.optional) {
            for file in &package.files {
                if !file.path.ends_with(".gguf") || file.path.contains('/') {
                    return None;
                }
                let mut url =
                    url::Url::parse("https://huggingface.co").expect("Hugging Face origin");
                url.path_segments_mut()
                    .expect("hierarchical Hugging Face URL")
                    .extend(package.source.repository.split('/'))
                    .push("resolve")
                    .push(&package.source.revision)
                    .push(&file.path);
                files.push(ModelFile {
                    name: file.path.clone(),
                    url,
                    bytes: file.bytes,
                    sha256: hex::decode(&file.sha256)
                        .expect("reviewed model digest")
                        .try_into()
                        .expect("SHA-256 length"),
                });
            }
        }
        // llama.cpp locates the remaining shards from the first file's name.
        let model = files
            .iter()
            .filter(|file| !file.name.starts_with("mmproj-"))
            .map(|file| &file.name)
            .min()?
            .clone();
        let projector = files
            .iter()
            .find(|file| file.name.starts_with("mmproj-"))
            .map(|file| file.name.clone());
        let mut identity = Sha256::new();
        for file in &files {
            identity.update(file.url.as_str().as_bytes());
            identity.update(file.bytes.to_le_bytes());
            identity.update(file.sha256);
        }
        Some(Self {
            name: entry.name.clone(),
            pin: ModelPin {
                id: hex::encode(identity.finalize()),
                files,
            },
            model,
            projector,
            context_tokens: entry.context_tokens.min(CONTEXT_TOKENS),
        })
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct LlamaView {
    runtime: ManagedView,
    models: Vec<ModelView>,
    loaded_model: Option<String>,
    download: Option<DownloadView>,
    job: Option<Job>,
}

#[derive(Deserialize, Serialize)]
struct ModelView {
    name: String,
    installed: bool,
}

#[derive(Deserialize, Serialize)]
struct DownloadView {
    name: String,
    progress: InstallProgress,
}

#[derive(Default)]
struct Activity {
    transition: Option<Transition>,
    install: Option<InstallJob>,
    download: Option<(&'static Profile, InstallJob)>,
    loaded: Option<Session>,
    job: Option<Job>,
    cancel_try: Option<oneshot::Sender<()>>,
    rejected: Option<String>,
    failure: Option<Failure>,
}

pub(super) struct Llama {
    pin: PackagePin,
    profiles: &'static [Profile],
    store: Store,
    home: PathBuf,
    supervisor: Arc<Mutex<Supervisor>>,
    activity: Arc<Mutex<Activity>>,
}

impl Llama {
    pub(super) fn new(platform: &Platform) -> Option<Self> {
        llama_pin().map(|pin| Self::with_pin(platform, pin))
    }

    fn with_pin(platform: &Platform, pin: PackagePin) -> Self {
        Self {
            pin,
            profiles: &PROFILES,
            store: Store::new(platform),
            home: platform.paths.dirs().data.join("runtimes").join(LLAMA_SLOT),
            supervisor: Arc::new(Mutex::new(Supervisor::new(platform, LLAMA_SLOT.into()))),
            activity: Arc::default(),
        }
    }

    pub(super) fn snapshot(&self) -> LlamaView {
        let activity = self.activity.lock().expect("llama-server activity");
        let inventory = self.store.inventory(LLAMA_SLOT);
        let failure = activity
            .failure
            .or_else(|| inventory.as_ref().err().copied());
        let inventory = inventory.unwrap_or_default();
        let can_install = [&inventory.active, &inventory.staged]
            .into_iter()
            .flatten()
            .all(|package| {
                package.version != self.pin.version || package.sha256 != self.pin.sha256
            });
        let process = if activity.transition.is_some() {
            ProcessState::Stopped
        } else {
            self.supervisor
                .lock()
                .expect("llama-server supervisor")
                .status()
        };
        LlamaView {
            runtime: ManagedView {
                pin_version: self.pin.version.clone(),
                download_bytes: self.pin.download_bytes,
                installed_version: inventory.active.map(|package| package.version),
                staged_version: inventory
                    .staged
                    .map(|package| package.version)
                    .filter(|version| Some(version) != activity.rejected.as_ref()),
                staged_failed: activity.rejected.is_some(),
                storage_path: None,
                can_install: can_install || activity.rejected.is_some(),
                can_rollback: inventory.previous.is_some(),
                process,
                transition: activity.transition,
                install: activity.install.as_ref().map(InstallJob::progress),
                failure,
            },
            models: self
                .profiles
                .iter()
                .map(|profile| ModelView {
                    name: profile.name.clone(),
                    installed: self.store.installed_model(&profile.pin).is_some(),
                })
                .collect(),
            loaded_model: activity
                .loaded
                .as_ref()
                .map(|loaded| loaded.model.profile.name.clone()),
            download: activity
                .download
                .as_ref()
                .map(|(profile, job)| DownloadView {
                    name: profile.name.clone(),
                    progress: job.progress(),
                }),
            job: activity.job.clone(),
        }
    }

    pub(super) fn command(
        &self,
        runtime: &Handle,
        command: &LlamaCommand,
    ) -> Result<(), Error<ErrorCode>> {
        use LlamaCommand as C;
        if matches!(command, C::CancelTry) {
            let mut activity = self.activity.lock().expect("llama-server activity");
            if let Some(cancel) = activity.cancel_try.take()
                && cancel.send(()).is_ok()
                && let Some(job) = &mut activity.job
            {
                job.state = JobState::Cancelling;
            }
            return Ok(());
        }
        if matches!(command, C::CancelInstall | C::CancelDownload) {
            let activity = self.activity.lock().expect("llama-server activity");
            let job = match command {
                C::CancelInstall => activity.install.as_ref(),
                _ => activity.download.as_ref().map(|(_, job)| job),
            };
            if let Some(job) = job {
                job.cancel();
            }
            return Ok(());
        }

        let view = self.snapshot().runtime;
        let mut activity = self.activity.lock().expect("llama-server activity");
        if activity.transition.is_some()
            || activity
                .job
                .as_ref()
                .is_some_and(|job| matches!(job.state, JobState::Running | JobState::Cancelling))
            || activity.install.as_ref().is_some_and(InstallJob::running)
            || activity
                .download
                .as_ref()
                .is_some_and(|(_, job)| job.running())
        {
            return Err(busy());
        }
        activity.failure = None;
        if let C::Try { prompt } = command {
            if prompt.trim().is_empty() || prompt.len() > 16 * 1024 {
                return Err(invalid(
                    "Enter a prompt up to 16 KiB",
                    "/args/command/prompt",
                ));
            }
            let session = activity
                .loaded
                .clone()
                .filter(|_| matches!(view.process, ProcessState::Running { .. }))
                .ok_or_else(|| {
                    crate::ipc::error(
                        ErrorCode::Conflict,
                        "Start a reviewed model first",
                        false,
                        json!({}),
                    )
                })?;
            let (cancel, cancelled) = oneshot::channel();
            activity.cancel_try = Some(cancel);
            activity.job = Some(Job {
                id: Uuid::now_v7().to_string(),
                kind: JobKind::Try,
                state: JobState::Running,
                tag: session.model.profile.name.clone(),
                completed_bytes: 0,
                total_bytes: 0,
                reply: String::new(),
                problem: None,
            });
            let prompt = prompt.clone();
            let state = self.activity.clone();
            runtime.spawn(async move {
                let reply = tokio::select! {
                    biased;
                    Ok(()) = cancelled => None,
                    result = session.reply(prompt) => Some(result),
                };
                let mut activity = state.lock().expect("llama-server activity");
                activity.cancel_try = None;
                let job = activity.job.as_mut().expect("llama-server prompt job");
                job.state = match reply {
                    None => JobState::Cancelled,
                    Some(Ok(reply)) => {
                        job.reply = reply;
                        JobState::Succeeded
                    }
                    Some(Err(problem)) => {
                        job.problem = Some(problem);
                        JobState::Failed
                    }
                };
            });
            return Ok(());
        }

        if let C::Download { model } = command {
            let profile = self.profile(model)?;
            activity.download = None;
            if self.store.installed_model(&profile.pin).is_none() {
                match self.store.install_model(runtime, &profile.pin) {
                    Ok(job) => activity.download = Some((profile, job)),
                    Err(failure) => activity.failure = Some(failure),
                }
            }
            return Ok(());
        }

        if matches!(command, C::Install) {
            activity.install = None;
            if view.can_install {
                match self.store.install_linked_archive(runtime, self.pin.clone()) {
                    Ok(job) => {
                        activity.rejected = None;
                        activity.install = Some(job);
                    }
                    Err(failure) => activity.failure = Some(failure),
                }
            }
            return Ok(());
        }

        let target = match command {
            C::Start { model } => {
                let profile = self.profile(model)?;
                if matches!(view.process, ProcessState::Running { .. })
                    && activity
                        .loaded
                        .as_ref()
                        .is_some_and(|loaded| loaded.model.profile.name == *model)
                {
                    return Ok(());
                }
                let which = if view.installed_version.is_some() {
                    StartPackage::Active
                } else {
                    StartPackage::Staged
                };
                Some((which, profile))
            }
            C::Activate { model } => Some((StartPackage::Staged, self.profile(model)?)),
            C::Rollback { model } => Some((StartPackage::Previous, self.profile(model)?)),
            C::Stop => None,
            _ => unreachable!("handled llama-server command"),
        };

        let launch = if let Some((which, profile)) = target {
            let version = match which {
                StartPackage::Active => view.installed_version.clone(),
                StartPackage::Staged => view.staged_version,
                StartPackage::Previous => view.can_rollback.then(String::new),
            };
            let Some((weights, version)) = self.store.installed_model(&profile.pin).zip(version)
            else {
                activity.failure = Some(Failure::PackageMissing);
                return Ok(());
            };
            Some((which, Loaded { profile, weights }, version))
        } else {
            None
        };

        let has_active = view.installed_version.is_some();
        let fallback = activity
            .loaded
            .clone()
            .filter(|_| matches!(view.process, ProcessState::Running { .. }));
        activity.install = None;
        activity.job = None;
        activity.transition = Some(match command {
            C::Rollback { .. } => Transition::RollingBack,
            C::Stop => Transition::Stopping,
            _ => Transition::Starting,
        });
        drop(activity);
        let state = self.activity.clone();
        let supervisor = self.supervisor.clone();
        let home = self.home.clone();
        let handle = runtime.clone();
        runtime.spawn_blocking(move || {
            let mut supervisor = supervisor.lock().expect("llama-server supervisor");
            let mut loaded = fallback.clone();
            let mut rejected = None;
            let result = supervisor.stop().and_then(|()| {
                loaded = None;
                let Some((which, model, version)) = launch else {
                    return Ok(());
                };
                match handle.block_on(model.start(&mut supervisor, which, &home)) {
                    Ok(session) => {
                        loaded = Some(session);
                        Ok(())
                    }
                    Err(failure) => {
                        if has_active
                            && matches!(which, StartPackage::Staged)
                            && failure == Failure::Readiness
                        {
                            rejected = Some(version);
                        }
                        if let Some(previous) = fallback {
                            loaded = handle
                                .block_on(previous.model.start(
                                    &mut supervisor,
                                    StartPackage::Active,
                                    &home,
                                ))
                                .ok();
                        }
                        Err(failure)
                    }
                }
            });
            drop(supervisor);
            let mut activity = state.lock().expect("llama-server activity");
            activity.loaded = loaded;
            if rejected.is_some() {
                activity.rejected = rejected;
            }
            activity.failure = result.err();
            activity.transition = None;
        });
        Ok(())
    }

    fn profile(&self, name: &str) -> Result<&'static Profile, Error<ErrorCode>> {
        self.profiles
            .iter()
            .find(|profile| profile.name == name)
            .ok_or_else(|| invalid("Select a reviewed GGUF model", "/args/command/model"))
    }
}

#[derive(Clone)]
struct Loaded {
    profile: &'static Profile,
    weights: PathBuf,
}

#[derive(Clone)]
struct Session {
    model: Loaded,
    client: reqwest::Client,
    endpoint: String,
    key: String,
}

impl Session {
    fn post(&self, route: &str) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}{route}", self.endpoint))
            .bearer_auth(&self.key)
    }

    async fn reply(&self, prompt: String) -> Result<String, Problem> {
        #[derive(Deserialize)]
        struct Completion {
            choices: Vec<Choice>,
        }

        #[derive(Deserialize)]
        struct Choice {
            message: Message,
        }

        #[derive(Deserialize)]
        struct Message {
            content: String,
        }

        let request = self.post("/v1/chat/completions").json(&json!({
            "model": self.model.profile.name,
            "messages": [{"role": "user", "content": prompt}],
            "max_tokens": 256,
            "stream": false,
        }));
        let completed: Completion = read_json(request, 2 * MAX_REPLY_BYTES).await?;
        let reply = completed
            .choices
            .into_iter()
            .next()
            .ok_or(Problem::InvalidResponse)?
            .message
            .content;
        if reply.len() > MAX_REPLY_BYTES {
            return Err(Problem::ReplyLimit);
        }
        Ok(reply)
    }
}

#[derive(Deserialize)]
struct Props {
    build_info: String,
    model_alias: String,
    model_path: PathBuf,
}

impl Loaded {
    async fn start(
        &self,
        supervisor: &mut Supervisor,
        which: StartPackage,
        home: &Path,
    ) -> Result<Session, Failure> {
        let address = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| Failure::Process)?;
        let model = self.weights.join(&self.profile.model);
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|_| Failure::Process)?;
        let key = hex::encode(secret);
        let mut env = Environment::new();
        env.set("HOME", home.as_os_str());
        env.set("PATH", "/usr/bin:/bin");
        env.set("LLAMA_API_KEY", &key);
        let mut args: Vec<OsString> = [
            "--host",
            "127.0.0.1",
            "--port",
            &address.port().to_string(),
            "--alias",
            &self.profile.name,
            "--ctx-size",
            &self.profile.context_tokens.to_string(),
            "--parallel",
            "1",
            "--no-webui",
            "--model",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        args.push(model.as_os_str().into());
        if let Some(projector) = &self.profile.projector {
            args.extend([
                "--mmproj".into(),
                self.weights.join(projector).into_os_string(),
            ]);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| Failure::Process)?;
        let endpoint = format!("http://{address}");
        let url = format!("{endpoint}/props");
        let probe = client
            .get(url)
            .bearer_auth(&key)
            .timeout(Duration::from_secs(2));
        supervisor
            .start(which, args, env, |package| async move {
                loop {
                    let request = probe.try_clone().expect("readiness request without a body");
                    if let Ok(props) = read_json::<Props>(request, PROBE_LIMIT).await {
                        let version = props.build_info.split('-').next();
                        return if version == Some(package.version.as_str())
                            && props.model_alias == self.profile.name
                            && props.model_path == model
                        {
                            Ok(())
                        } else {
                            Err(Failure::Readiness)
                        };
                    }
                    // The supervisor owns the readiness deadline and observes child exit.
                    tokio::time::sleep(BACKOFF).await;
                }
            })
            .await?;
        Ok(Session {
            model: self.clone(),
            client,
            endpoint,
            key,
        })
    }
}

async fn read_json<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
    limit: usize,
) -> Result<T, Problem> {
    let fault = |error: reqwest::Error| {
        if error.is_timeout() {
            Problem::Deadline
        } else {
            Problem::Runtime
        }
    };
    let mut response = request.send().await.map_err(fault)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Problem::Runtime);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(fault)? {
        if body.len() + chunk.len() > limit {
            return Err(Problem::ReplyLimit);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Problem::InvalidResponse)
}

#[cfg(test)]
mod tests;
