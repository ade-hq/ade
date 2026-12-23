//! A question, a proposal or a permission request that now waits for the owner (core IPC §4.9):
//! each is announced once, in the language of the interface.

use std::sync::Arc;

use super::{Notifications, Reason};
use crate::supervisor::Service;

#[derive(Clone, Copy)]
pub(crate) enum Asks {
    Question,
    Proposal,
    Permission,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Language {
    English,
    Russian,
}

impl Language {
    /// The window's own rule (`ui/src/strings.ts`): the language chosen in Settings, else the
    /// system's, and English for one the interface does not have.
    pub(super) fn of(chosen: Option<&str>, system: Option<&str>) -> Self {
        let tag = chosen.or(system).unwrap_or_default();
        match tag.split('-').next() {
            Some(base) if base.eq_ignore_ascii_case("ru") => Self::Russian,
            _ => Self::English,
        }
    }
}

impl Asks {
    /// What the notice says, and the words of its link.
    pub(super) fn words(self, language: Language) -> (&'static str, &'static str) {
        match (self, language) {
            (Self::Question, Language::English) => ("Asks you a question", "Open the question"),
            (Self::Question, Language::Russian) => ("Задаёт вам вопрос", "Открыть вопрос"),
            (Self::Proposal, Language::English) => {
                ("Waits for your decision on a proposal", "Open the proposal")
            }
            (Self::Proposal, Language::Russian) => {
                ("Ждёт вашего решения по предложению", "Открыть предложение")
            }
            (Self::Permission, Language::English) => ("Needs your permission", "Open the request"),
            (Self::Permission, Language::Russian) => ("Нужно ваше разрешение", "Открыть запрос"),
        }
    }
}

impl Notifications {
    /// What is asked stays in the core: a channel gets who asks and
    /// a link to its row in the list of what waits, and a press on the desktop's notice opens
    /// that row in ADE's window.
    pub(crate) fn owner_asked(
        &self,
        service: &Arc<Service>,
        asks: Asks,
        (project, agent): (&str, &str),
        row: &str,
    ) {
        service.trace(match asks {
            Asks::Question => "notifications.owner_question",
            Asks::Proposal => "notifications.owner_proposal",
            Asks::Permission => "notifications.owner_permission",
        });
        let language = Language::of(
            service.chosen_language().as_deref(),
            ade_platform::interface_locale().as_deref(),
        );
        let (text, label) = asks.words(language);
        self.deliver_labelled(
            service,
            Reason::Input,
            (format!("{project} · {agent}"), text.into()),
            service.remote.waiting_link(row),
            label,
            Some(row),
        );
    }
}
