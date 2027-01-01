//! What the sender of a letter, or whoever gives a task, hears while the agent's client is asked who
//! pays (docs/contracts/accounts.md 1.7). Both are stored by then, so nothing is lost with the
//! answer.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{
    ipc::object,
    pty::{ASKING_MS, LetterWay},
    store::Store,
    supervisor::Service,
    wire::{JsonObject, requests::Request, tasks::*},
};

const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The answer waits a moment for what becomes of the letter. Other requests go on meanwhile.
pub(crate) struct Outcome {
    service: Arc<Service>,
    role: String,
    /// Not for a task: its answer has no letter.
    letter: Option<String>,
    /// A person has answered the agent's own question, and reads why the answer waits.
    answers: bool,
    /// Whether that caller knows `letters_held`.
    held: bool,
    until: Instant,
}

impl Outcome {
    /// Nothing where the letter goes at once, or the answer already says why it waits.
    pub(crate) fn of(
        service: &Arc<Service>,
        request: &Request,
        answer: &JsonObject,
        held: bool,
    ) -> Option<Self> {
        let (role, letter, answers) = match request {
            Request::MailSend(_) => {
                let message = answer.get("message")?;
                let letter = message["id"].as_str()?;
                let answers = message["kind"] == "answer" && message["from"]["kind"] == "owner";
                let role = message["to"]["role_id"].as_str()?;
                (role, Some(letter.into()), answers)
            }
            Request::ProposalVerdict(_) => {
                let proposal = answer.get("proposal")?;
                let round = &proposal["current_round"];
                let revision = round["verdict"]["revision"].as_u64()?;
                let handle = service.store_handle()?;
                let letter = (handle.lock().expect("store poisoned"))
                    .owner_verdict_mail(
                        proposal["id"].as_str()?,
                        round["number"].as_u64()?,
                        revision,
                    )
                    .ok()??;
                (
                    proposal["asked_by"]["role_id"].as_str()?,
                    Some(letter),
                    true,
                )
            }
            Request::TaskDispatch(call)
                if !["queued_dispatch", "unread_dispatch"]
                    .iter()
                    .any(|other| answer.contains_key(*other)) =>
            {
                let TaskHolder::Role { role_id } = &call.args.to else {
                    return None;
                };
                (role_id.as_str(), None, false)
            }
            _ => return None,
        };
        let outcome = Self {
            service: service.clone(),
            role: role.into(),
            letter,
            answers,
            held,
            until: Instant::now() + Duration::from_millis(ASKING_MS.unsigned_abs()),
        };
        let says = |message: &Value| !message["delivery"]["kept"].is_null();
        match outcome.look()? {
            LetterWay::Asks => Some(outcome),
            // The client was asked before this letter came.
            LetterWay::Kept(TaskMailKept::Asking) if !answer.get("message").is_some_and(says) => {
                Some(outcome)
            }
            LetterWay::Kept(_) if answers => Some(outcome),
            // The reply is older than the word that lets this answer through.
            LetterWay::Open if answers && answer.get("message").is_some_and(says) => Some(outcome),
            LetterWay::Open | LetterWay::Kept(_) => None,
        }
    }

    fn look(&self) -> Option<LetterWay> {
        let store = self.service.store_handle()?;
        let store = store.lock().expect("store poisoned");
        Some(self.way(&store))
    }

    fn way(&self, store: &Store) -> LetterWay {
        // One that has been read already waits for nobody.
        let gone = self.letter.as_ref().is_some_and(|letter| {
            let letter = store.mail(letter).ok().flatten();
            letter.is_none_or(|letter| letter.delivery.state != TaskMailDeliveryState::Queued)
        });
        if gone {
            return LetterWay::Open;
        }
        let service = &self.service;
        if (self.letter.as_ref())
            .is_some_and(|letter| service.pty.lets_through(service, store, &self.role, letter))
        {
            return LetterWay::Open;
        }
        service.pty.letter_way(service, store, &self.role)
    }

    /// The store is held for one look at a time.
    pub(crate) async fn finish(self, mut answer: JsonObject) -> JsonObject {
        while Instant::now() < self.until
            && self.service.pty.check_stopping().is_ok()
            && matches!(self.look(), Some(LetterWay::Asks))
        {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        if self.tells(&mut answer).is_none() {
            self.service.trace("mail.outcome_unread");
        }
        answer
    }

    fn tells(&self, answer: &mut JsonObject) -> Option<()> {
        let store = self.service.store_handle()?;
        let store = store.lock().expect("store poisoned");
        let kept = match self.way(&store) {
            LetterWay::Open => None,
            LetterWay::Asks => Some(TaskMailKept::Asking),
            LetterWay::Kept(kept) => Some(kept),
        };
        if self.answers
            && self.held
            && let Some(kept) = kept
        {
            // A letter says it itself.
            if !answer.contains_key("message") {
                answer.insert("kept".into(), serde_json::to_value(kept).ok()?);
            }
            if let Some(held) =
                self.service
                    .pty
                    .role_letters_held(&self.service, &store, &self.role)
            {
                answer.insert("letters_held".into(), Value::Object(object(held)));
            }
        }
        if !answer.contains_key("message") && self.answers {
            return Some(());
        }
        if let Some(letter) = &self.letter {
            let mut message = store.mail(letter).ok()??;
            super::mail::shows_its_way(&self.service, &store, &mut message);
            message.delivery.kept = kept;
            let shown = answer.get_mut("message")?.as_object_mut()?;
            shown.insert("delivery".into(), Value::Object(object(message.delivery)));
        } else if kept.is_some() {
            let role = store.role(&self.role).ok()??;
            let unread = TaskUnreadDispatch {
                role: role.key.clone(),
                title: role.shown_title().into(),
                resume: false,
                resume_by_owner: false,
                kept,
            };
            answer.insert("unread_dispatch".into(), Value::Object(object(unread)));
        }
        Some(())
    }
}
