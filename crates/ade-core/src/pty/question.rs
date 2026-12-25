//! The open question of a tab, and the person's answer to it from the page (core-ipc.md 4.5.16).

use serde_json::json;

use super::{Manager, Result, enter, input, terminal};
use crate::{
    agents::{
        opencode::{
            monitor::Monitor,
            question::{Answered, NotSent},
            server::REQUEST_TIMEOUT,
        },
        waits,
    },
    ipc::{error, internal},
    supervisor::{Service, now},
    wire::{
        agents::{AnswerArgs, AnswerResult, QuestionArgs, QuestionResult},
        common::{ErrorCode, Principal},
    },
};

/// An answer that OpenCode was given and has not confirmed.
pub(crate) struct AnswerWait(tokio::sync::oneshot::Receiver<Answered>);

/// The question is answered already, here or at the computer, or the agent withdrew it.
fn answered() -> super::Failure {
    error(
        ErrorCode::Conflict,
        "The question is already answered",
        false,
        json!({"reason": "question_answered"}),
    )
}

impl AnswerWait {
    pub(crate) async fn finish(self) -> Result<AnswerResult> {
        // The sender is dropped with the generation, and then nobody knows whether it arrived.
        match self.0.await.unwrap_or(Answered::Silent) {
            Answered::Taken => Ok(AnswerResult {}),
            Answered::Gone => Err(answered()),
            Answered::Refused => Err(internal()),
            Answered::Silent => Err(error(
                ErrorCode::Timeout,
                "The agent's client did not confirm the answer",
                true,
                json!({"what": "answer", "after_ms": REQUEST_TIMEOUT.as_millis()}),
            )),
        }
    }
}

impl Manager {
    /// Handle agent.question.
    pub(crate) fn question(
        &self,
        service: &Service,
        args: &QuestionArgs,
    ) -> Result<QuestionResult> {
        let shared = service.store_handle().ok_or_else(internal)?;
        terminal(&shared.lock().expect("store poisoned"), &args.terminal_id)?;
        let running = self
            .get(&args.terminal_id)
            .and_then(|session| session.running());
        let question = running.and_then(|process| {
            let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
            let question = monitor.as_ref().and_then(Monitor::question)?;
            let id = waits::request_id(process.generation, &question.id);
            Some(question.shown(id))
        });
        Ok(QuestionResult { question })
    }

    /// Handle agent.answer. Nothing is typed, so the terminal's size keeps its owner.
    pub(crate) fn answer(
        &self,
        service: &Service,
        principal: &Principal,
        args: &AnswerArgs,
    ) -> Result<AnswerWait> {
        let shared = service.store_handle().ok_or_else(internal)?;
        terminal(&shared.lock().expect("store poisoned"), &args.terminal_id)?;
        let session = self.get(&args.terminal_id).ok_or_else(|| input::ended(0))?;
        // As for `terminal.input`: a move answers the same in each of its phases.
        session.refuse_moving()?;
        let process = session.running().ok_or_else(|| input::ended(0))?;
        if process.writer.handover_held() {
            return Err(input::handover_conflict());
        }
        let request = args
            .id
            .strip_prefix(&waits::request_id(process.generation, ""))
            .ok_or_else(answered)?;
        let _pass = enter(&service.lan.fence, principal)?;
        let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
        let monitor = monitor.as_ref().ok_or_else(answered)?;
        match monitor.answer(request, &args.choice) {
            Ok(wait) => {
                eprintln!("ADE861 answered-on-page {}", now());
                process.mail_wake.person_answered(now());
                Ok(AnswerWait(wait))
            }
            Err(NotSent::Gone) => Err(answered()),
            Err(NotSent::NoSuchChoice) => Err(error(
                ErrorCode::InvalidArgument,
                "The question has no such choice",
                false,
                json!({"pointer": "/args/choice"}),
            )),
        }
    }
}
