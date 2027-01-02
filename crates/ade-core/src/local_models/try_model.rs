//! Volatile, connection-owned Try results for managed local models.

mod http;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use http_body_util::BodyExt;
use hyper::StatusCode;
use serde_json::{Value, json};
use tokio::{sync::watch, time};
use uuid::Uuid;

use super::{MAX_REPLY_BYTES, invalid};
use crate::{
    events::ConnectionId,
    ipc,
    runtime_packages::{
        serving::{EventFraming, SILENCE_BOUND, ServingError},
        strata::serving::Service as StrataService,
        workload::{FailureReason, Outcome, StreamEnd, StreamRecorder, TokenCoverage},
    },
    supervisor::Service,
    wire::{
        common::{Error, ErrorCode},
        local_models::{
            EngineBackend, EngineId, TryCancelResult, TryFailure, TryMeasurements, TryReadArgs,
            TryReadResult, TryStartArgs, TryStartResult, TryState, TryTarget,
        },
    },
};

const QUESTION_BYTES: usize = 4096;
const TOKEN_LIMIT: u32 = 1024;
const DEADLINE: Duration = Duration::from_secs(180);
const READINESS_BOUND: Duration = Duration::from_secs(2);
const TEARDOWN_BOUND: Duration = Duration::from_secs(2);
const RESULT_LIFETIME: Duration = Duration::from_secs(300);

/// Constructed only for a ready managed launch with text logging disabled.
#[derive(Clone)]
pub(crate) struct LiveModel {
    pub launch: Uuid,
    pub engine: EngineId,
    pub backend: Option<EngineBackend>,
    pub model: String,
    pub origin: String,
    pub key: String,
    pub strata: Option<Arc<StrataService>>,
}

impl LiveModel {
    pub(crate) async fn ready(&self) -> bool {
        match &self.strata {
            Some(service) => time::timeout(READINESS_BOUND, service.model_ready())
                .await
                .unwrap_or(false),
            None => true,
        }
    }
}

#[derive(Default)]
pub(crate) struct ModelTries {
    sessions: Mutex<HashMap<ConnectionId, Session>>,
}

#[derive(Default)]
struct Session {
    connected: bool,
    targets: Vec<(Uuid, Uuid)>,
    answer: Option<Arc<Attempt>>,
}

struct Attempt {
    id: Uuid,
    launch: Uuid,
    cancel: watch::Sender<bool>,
    result: Mutex<ResultState>,
}

struct ResultState {
    text: String,
    state: TryState,
    measurements: Option<TryMeasurements>,
    failure: Option<FailureReason>,
    active: bool,
    expired: bool,
}

impl ModelTries {
    pub(crate) fn connect(&self, connection: ConnectionId) {
        self.sessions.lock().expect("model try sessions").insert(
            connection,
            Session {
                connected: true,
                ..Session::default()
            },
        );
    }

    pub(crate) fn disconnect(&self, connection: ConnectionId) {
        let mut sessions = self.sessions.lock().expect("model try sessions");
        if let Some(session) = sessions.get_mut(&connection) {
            session.connected = false;
            session.targets.clear();
            if let Some(answer) = &session.answer {
                answer.cancel.send_replace(true);
                let mut result = answer.result.lock().expect("model try result");
                result.text = String::new();
                result.measurements = None;
                result.expired = true;
            }
        }
        // Retain only an active reservation until the request body and response have been dropped.
        if !sessions.get(&connection).is_some_and(Session::active) {
            sessions.remove(&connection);
        }
    }

    pub(crate) fn targets(
        &self,
        connection: ConnectionId,
        models: Vec<LiveModel>,
    ) -> Vec<TryTarget> {
        let mut sessions = self.sessions.lock().expect("model try sessions");
        let Some(session) = sessions
            .get_mut(&connection)
            .filter(|session| session.connected)
        else {
            return Vec::new();
        };
        let mut existing = std::mem::take(&mut session.targets);
        let mut targets = Vec::with_capacity(models.len());
        for model in models {
            let target_id = existing
                .iter()
                .position(|(_, launch)| *launch == model.launch)
                .map_or_else(Uuid::now_v7, |index| existing.swap_remove(index).0);
            session.targets.push((target_id, model.launch));
            targets.push(TryTarget {
                target_id,
                engine: model.engine,
                backend: model.backend,
                model: model.model,
            });
        }
        targets
    }

    pub(crate) fn start(
        &self,
        service: &Arc<Service>,
        connection: ConnectionId,
        args: &TryStartArgs,
    ) -> Result<Value, Error<ErrorCode>> {
        if args.question.len() > QUESTION_BYTES || args.question.trim().is_empty() {
            return Err(invalid(
                "Enter a question of at most 4096 bytes",
                "/args/question",
            ));
        }
        let mut sessions = self.sessions.lock().expect("model try sessions");
        let session = sessions
            .get(&connection)
            .filter(|session| session.connected)
            .ok_or_else(missing)?;
        let (_, launch) = session
            .targets
            .iter()
            .find(|(id, _)| *id == args.target_id)
            .ok_or_else(missing)?;
        let model = service
            .local_models
            .live_try_model(*launch)
            .ok_or_else(|| conflict("model_stopped"))?;
        if session.active()
            || sessions.values().any(|session| {
                session
                    .answer
                    .as_ref()
                    .is_some_and(|try_| try_.launch == model.launch && try_.active())
            })
        {
            return Err(conflict("busy"));
        }
        let (cancel, stopped) = watch::channel(false);
        let attempt = Arc::new(Attempt {
            id: Uuid::now_v7(),
            launch: model.launch,
            cancel,
            result: Mutex::new(ResultState {
                text: String::new(),
                state: TryState::Waiting,
                measurements: None,
                failure: None,
                active: true,
                expired: false,
            }),
        });
        let reply = serde_json::to_value(TryStartResult {
            try_id: attempt.id,
            engine: model.engine,
            model: model.model.clone(),
        })
        .expect("try_start result serializes");
        sessions
            .get_mut(&connection)
            .expect("connected model try session")
            .answer = Some(attempt.clone());
        let service = Arc::downgrade(service);
        let question = args.question.clone();
        tokio::spawn(run(service, connection, attempt, model, question, stopped));
        Ok(reply)
    }

    pub(crate) fn read(
        &self,
        connection: ConnectionId,
        args: &TryReadArgs,
    ) -> Result<Value, Error<ErrorCode>> {
        let attempt = self.answer(connection, args.try_id)?;
        let result = attempt.result.lock().expect("model try result");
        if result.expired {
            return Err(missing());
        }
        let delta = result
            .text
            .get(args.after..)
            .ok_or_else(|| invalid("Invalid answer cursor", "/args/after"))?;
        let reply = TryReadResult {
            next: result.text.len(),
            delta: delta.to_owned(),
            state: result.state,
            measurements: result.measurements,
            failure: result.failure.map(|failure| match failure {
                FailureReason::Request => TryFailure::Request,
                FailureReason::Engine => TryFailure::Engine,
                FailureReason::Deadline => TryFailure::Deadline,
                FailureReason::Interrupted => TryFailure::Interrupted,
            }),
        };
        Ok(serde_json::to_value(reply).expect("try_read result serializes"))
    }

    pub(crate) fn cancel(
        &self,
        connection: ConnectionId,
        id: Uuid,
    ) -> Result<Value, Error<ErrorCode>> {
        let attempt = self.answer(connection, id)?;
        let result = attempt.result.lock().expect("model try result");
        if result.expired {
            return Err(missing());
        }
        let state = if result.active {
            attempt.cancel.send_replace(true);
            TryState::Stopped
        } else {
            result.state
        };
        Ok(serde_json::to_value(TryCancelResult { state }).expect("try_cancel result serializes"))
    }

    fn answer(&self, connection: ConnectionId, id: Uuid) -> Result<Arc<Attempt>, Error<ErrorCode>> {
        self.sessions
            .lock()
            .expect("model try sessions")
            .get(&connection)
            .filter(|session| session.connected)
            .and_then(|session| session.answer.as_ref())
            .filter(|answer| answer.id == id)
            .cloned()
            .ok_or_else(missing)
    }

    #[cfg(test)]
    pub(crate) fn has_any_stored_text(&self) -> bool {
        self.sessions
            .lock()
            .expect("model try sessions")
            .values()
            .any(|session| {
                session.answer.as_ref().is_some_and(|attempt| {
                    !attempt
                        .result
                        .lock()
                        .expect("model try result")
                        .text
                        .is_empty()
                })
            })
    }

    #[cfg(test)]
    pub(crate) fn session_count(&self) -> usize {
        self.sessions.lock().expect("model try sessions").len()
    }
}

impl Session {
    fn active(&self) -> bool {
        self.answer.as_ref().is_some_and(|answer| answer.active())
    }
}

impl Attempt {
    fn active(&self) -> bool {
        self.result.lock().expect("model try result").active
    }
}

fn conflict(reason: &str) -> Error<ErrorCode> {
    ipc::error(
        ErrorCode::Conflict,
        "The model is unavailable for this question",
        true,
        json!({"reason": reason}),
    )
}

fn missing() -> Error<ErrorCode> {
    ipc::error(
        ErrorCode::NotFound,
        "No such model target or answer",
        false,
        json!({}),
    )
}

async fn run(
    service: Weak<Service>,
    connection: ConnectionId,
    attempt: Arc<Attempt>,
    model: LiveModel,
    question: String,
    mut stopped: watch::Receiver<bool>,
) {
    let origin = Instant::now();
    let mut recorder = StreamRecorder::new(|| origin.elapsed());
    let live = || {
        service
            .upgrade()
            .is_some_and(|service| service.local_models.live_try_model(model.launch).is_some())
    };
    let mut unready = false;
    let mut driver = None;
    let end = tokio::select! {
        biased;
        _ = stopped.wait_for(|stopped| *stopped) => StreamEnd::Stopped,
        _ = until_model_stops(live) => StreamEnd::Failed(FailureReason::Interrupted),
        outcome = time::timeout(DEADLINE, async {
            if !model.ready().await {
                unready = true;
                return StreamEnd::Failed(FailureReason::Interrupted);
            }
            answer(&model, question, &attempt, &mut recorder, origin, &mut driver).await
        }) => {
            outcome.unwrap_or(StreamEnd::Failed(FailureReason::Deadline))
        }
    };
    let outcome = recorder.finish(end, TokenCoverage::Counted);
    if let Some(driver) = driver.take() {
        driver.close(TEARDOWN_BOUND).await;
    }
    let model_stopped = unready || !live();
    {
        let mut result = attempt.result.lock().expect("model try result");
        result.active = false;
        if !result.expired {
            result.state = if *attempt.cancel.borrow() {
                TryState::Stopped
            } else if model_stopped {
                TryState::ModelStopped
            } else {
                match outcome.outcome {
                    Outcome::Finished => TryState::Finished,
                    Outcome::Cut => TryState::Cut,
                    Outcome::Stopped => TryState::Stopped,
                    Outcome::Failed(reason) => {
                        result.failure = Some(reason);
                        TryState::Failed
                    }
                }
            };
            result.measurements = Some(TryMeasurements {
                first_word_ms: outcome
                    .measurements
                    .time_to_first_word
                    .and_then(|d| d.as_millis().try_into().ok()),
                tokens_per_second: outcome.measurements.tokens_per_second,
            });
        }
    }
    if let Some(service) = service.upgrade() {
        let mut sessions = service
            .local_models
            .tries
            .sessions
            .lock()
            .expect("model try sessions");
        if sessions
            .get(&connection)
            .is_some_and(|session| !session.connected)
        {
            sessions.remove(&connection);
        }
    }
    // A replacement or disconnect drops its result immediately. The timer owns no answer text.
    let current = Arc::downgrade(&attempt);
    drop(attempt);
    time::sleep(RESULT_LIFETIME).await;
    if let Some(attempt) = current.upgrade() {
        let mut result = attempt.result.lock().expect("model try result");
        result.text = String::new();
        result.measurements = None;
        result.expired = true;
    }
}

async fn answer(
    model: &LiveModel,
    question: String,
    attempt: &Attempt,
    recorder: &mut StreamRecorder<impl FnMut() -> Duration>,
    origin: Instant,
    driver: &mut Option<http::Connection>,
) -> StreamEnd {
    let request_failed = StreamEnd::Failed(FailureReason::Request);
    let model_id = model
        .strata
        .as_ref()
        .map_or(model.model.as_str(), |service| service.model_id());
    let mut payload = json!({
        "model": model_id,
        "messages": [{"role": "user", "content": question}],
        "max_tokens": TOKEN_LIMIT,
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    match model.engine {
        EngineId::LlamaServer => {
            payload["cache_prompt"] = json!(false);
            payload["logprobs"] = json!(true);
        }
        EngineId::Vllm => payload["return_token_ids"] = json!(true),
        _ => {}
    }
    let body = serde_json::to_vec(&payload).expect("model try body serializes");
    drop(payload);
    let response = time::timeout(
        SILENCE_BOUND,
        http::post_with_driver(&model.origin, &model.key, body, driver),
    )
    .await;
    let (response, sent) = match response {
        Ok(Some(parts)) => parts,
        Ok(None) => return request_failed,
        Err(_) => return StreamEnd::Failed(FailureReason::Deadline),
    };
    if response.status() != StatusCode::OK {
        return request_failed;
    }
    if let Some(sent) = sent.get() {
        recorder.request_sent_at(sent.saturating_duration_since(origin));
    }
    let mut body = response.into_body();
    let mut events = EventFraming::default();
    loop {
        match time::timeout(SILENCE_BOUND, body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Ok(chunk) = frame.into_data() {
                    let done = events.read(&chunk, |payload| {
                        let mut overflow = false;
                        let terminal = recorder.read_chat_event(payload, |piece| {
                            let mut result = attempt.result.lock().expect("model try result");
                            if *attempt.cancel.borrow() || result.expired {
                                return;
                            }
                            if let Some(text) = piece.text {
                                overflow = result.text.len() + text.len() > MAX_REPLY_BYTES;
                                if !overflow {
                                    result.text.push_str(text);
                                    result.state = TryState::Answering;
                                }
                            } else if piece.thinking && result.state == TryState::Waiting {
                                result.state = TryState::Thinking;
                            }
                        });
                        if overflow {
                            Err(ServingError::Interrupted)
                        } else {
                            Ok(terminal)
                        }
                    });
                    match done {
                        Ok(false) => {}
                        Ok(true) => return StreamEnd::Eof,
                        Err(_) => return StreamEnd::Failed(FailureReason::Interrupted),
                    }
                }
            }
            Ok(None) => return StreamEnd::Eof,
            Ok(Some(Err(_))) => return StreamEnd::Failed(FailureReason::Interrupted),
            Err(_) => return StreamEnd::Failed(FailureReason::Deadline),
        }
    }
}

async fn until_model_stops(live: impl Fn() -> bool) {
    let mut liveness = time::interval(Duration::from_millis(200));
    loop {
        liveness.tick().await;
        if !live() {
            return;
        }
    }
}
