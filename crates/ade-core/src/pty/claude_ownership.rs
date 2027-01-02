//! The ownership question in Claude Code's rendered terminal.

use std::time::{Duration, Instant};

#[derive(Default)]
enum OwnerCheck {
    #[default]
    Ready,
    Checking,
    ScreenChanged,
    RetryAt(Instant),
    Done,
}

const MISMATCH: &str = "This session belongs to another account";
const COPY: &str = "Copy this session to ";
const DISCLOSURE: &str = "Continuing this conversation in a new account shares its history, including the files that Claude read, with that account.";

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Dialog {
    Unknown,
    Choose { login: String, focused: usize },
    Confirm { login: String, focused: usize },
}

#[derive(Default)]
pub(super) struct Ownership {
    screen: Option<Dialog>,
    chosen_login: Option<String>,
    pub(super) copy_login: Option<String>,
    checking_copy: bool,
    owner_check: OwnerCheck,
    pub(super) delivery: Delivery,
    /// adehq took the conversation to this account with nobody's press: a recovery, or a start
    /// of the queue on another account of the plan. The account is the one of the generation,
    /// and the project's yes to the copy is required.
    pub(super) unattended: bool,
    pub(super) owner_selected_account: bool,
}

#[derive(Clone, Default)]
pub(super) enum Delivery {
    #[default]
    None,
    Unknown,
    Exact(String),
}

impl Ownership {
    pub(super) fn for_launch(prompt: Option<String>, unattended: bool) -> Self {
        Self {
            delivery: prompt.map_or(Delivery::None, Delivery::Exact),
            unattended,
            ..Self::default()
        }
    }

    pub(super) fn input(&mut self, bytes: &[u8]) {
        if !self.waiting() && bytes.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
            self.delivery = Delivery::Unknown;
        }
    }

    pub(super) fn reported_prompt(&mut self, prompt: Option<&str>) {
        if !matches!(self.delivery, Delivery::Exact(_)) {
            self.delivery = prompt
                .filter(|text| !text.is_empty())
                .map_or(Delivery::Unknown, |text| Delivery::Exact(text.into()));
        }
    }

    pub(super) fn finished_turn(&mut self) {
        if !self.waiting() {
            self.delivery = Delivery::None;
        }
    }

    pub(super) fn has_menu(&self) -> bool {
        self.screen.is_some()
    }

    pub(super) fn waiting(&self) -> bool {
        self.has_menu() || self.copy_login.is_some()
    }

    pub(super) fn begin_copy_check(&mut self, login: &str) -> bool {
        if self.checking_copy || self.copy_login.as_deref() != Some(login) {
            return false;
        }
        self.checking_copy = true;
        true
    }

    pub(super) fn end_copy_check(&mut self) {
        self.checking_copy = false;
    }

    pub(super) fn observe(&mut self, screen: Option<Dialog>) -> bool {
        if screen == self.screen {
            return false;
        }
        if matches!(screen, Some(Dialog::Choose { .. })) {
            self.copy_login = None;
            self.chosen_login = None;
        }
        self.owner_check = match self.owner_check {
            OwnerCheck::Checking | OwnerCheck::ScreenChanged => OwnerCheck::ScreenChanged,
            _ => OwnerCheck::Ready,
        };
        self.screen = screen;
        true
    }

    pub(super) fn begin_owner_check(&mut self, now: Instant) -> Option<Dialog> {
        match self.owner_check {
            OwnerCheck::Ready => {}
            OwnerCheck::RetryAt(at) if now >= at => {}
            _ => return None,
        }
        let screen = self.screen.as_ref()?;
        self.copy_key(screen)?;
        self.owner_check = OwnerCheck::Checking;
        Some(screen.clone())
    }

    pub(super) fn finish_owner_check(&mut self, login: Option<&str>, now: Instant) -> bool {
        if matches!(self.owner_check, OwnerCheck::ScreenChanged) {
            self.owner_check = OwnerCheck::Ready;
            return false;
        }
        if !matches!(self.owner_check, OwnerCheck::Checking) {
            return false;
        }
        let Some(login) = login else {
            self.owner_check = OwnerCheck::RetryAt(now + Duration::from_secs(30));
            return false;
        };
        if self.screen.as_ref().and_then(Dialog::login) != Some(login) {
            self.owner_check = OwnerCheck::Done;
            return false;
        }
        // If the write cannot go through, check the login again before retrying.
        self.owner_check = OwnerCheck::RetryAt(now + Duration::from_secs(30));
        true
    }

    pub(super) fn sent_automatic_key(&mut self, key: &[u8]) {
        self.owner_check = OwnerCheck::Done;
        self.answered(key);
    }

    pub(super) fn copy_key(&self, expected: &Dialog) -> Option<&'static [u8]> {
        if self.screen.as_ref() != Some(expected) {
            return None;
        }
        match expected {
            Dialog::Choose { focused: 2, .. } => Some(b"\r"),
            Dialog::Choose { .. } => Some(b"\x1b[B"),
            Dialog::Confirm { login, focused } if self.chosen_login.as_ref() == Some(login) => {
                if *focused == 0 {
                    Some(b"\r")
                } else {
                    Some(b"\x1b[A")
                }
            }
            _ => None,
        }
    }

    pub(super) fn answered(&mut self, key: &[u8]) {
        if key == b"\x1b" {
            self.chosen_login = None;
        }
        if key != b"\r" {
            return;
        }
        match &self.screen {
            Some(Dialog::Choose { login, focused: 2 }) => {
                self.chosen_login = Some(login.clone());
            }
            Some(Dialog::Confirm { login, focused: 0 })
                if self.chosen_login.as_ref() == Some(login) =>
            {
                self.copy_login = self.chosen_login.take();
            }
            _ => self.chosen_login = None,
        }
    }
}

impl Dialog {
    pub(super) fn login(&self) -> Option<&str> {
        match self {
            Self::Choose { login, .. } | Self::Confirm { login, .. } => Some(login),
            Self::Unknown => None,
        }
    }
}

pub(super) fn menu_key(bytes: &[u8]) -> bool {
    matches!(
        bytes,
        b"\r" | b"\x1b" | b"\x1b[A" | b"\x1b[B" | b"\x1bOA" | b"\x1bOB"
    )
}

/// Unknown layouts still need a person. Only a complete menu can authorize a key.
pub(super) fn read(rows: &[String]) -> Option<Dialog> {
    let rows: Vec<_> = rows
        .iter()
        .map(|row| row.trim())
        .filter(|row| !row.is_empty())
        .collect();
    let title = rows.iter().rposition(|row| hint(row))?;
    let complete_start = title == 0
        || rows
            .get(title - 1)
            .is_some_and(|line| line.chars().count() >= 3 && line.chars().all(|ch| ch == '▔'));
    if !complete_start || rows[..title].iter().any(|row| hint(row)) {
        return Some(Dialog::Unknown);
    }
    Some(exact(&rows[title..]).unwrap_or(Dialog::Unknown))
}

fn hint(row: &str) -> bool {
    row.starts_with(MISMATCH) || row.starts_with(COPY)
}

fn exact(rows: &[&str]) -> Option<Dialog> {
    match rows {
        [
            MISMATCH,
            started_as,
            logged_in,
            exit,
            change,
            copy,
            "enter to confirm · esc to exit",
        ] => {
            let previous = started_as.strip_prefix("Started as ")?;
            let login = logged_in.strip_prefix("Logged in as ")?;
            let (labels, focused) = menu([exit, change, copy])?;
            let target = labels[2]
                .strip_prefix("Copy to ")?
                .strip_suffix(" and continue")?;
            if previous.is_empty()
                || !email(login)
                || target != login
                || labels[..2] != ["Exit Claude Code", "Change login"]
            {
                return None;
            }
            Some(Dialog::Choose {
                login: login.to_owned(),
                focused,
            })
        }
        [
            title,
            disclosure @ ..,
            proceed,
            back,
            "enter to confirm · esc to cancel",
        ] => {
            let login = title.strip_prefix(COPY)?.strip_suffix('?')?;
            let (labels, focused) = menu([proceed, back])?;
            if !email(login)
                || labels != ["Continue", "Go Back"]
                || disclosure.join(" ") != DISCLOSURE
            {
                return None;
            }
            Some(Dialog::Confirm {
                login: login.to_owned(),
                focused,
            })
        }
        _ => None,
    }
}

fn email(value: &str) -> bool {
    !value.chars().any(char::is_whitespace)
        && value.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

fn menu<const N: usize>(mut labels: [&str; N]) -> Option<([&str; N], usize)> {
    let mut focus = None;
    for (index, label) in labels.iter_mut().enumerate() {
        if let Some(text) = label.strip_prefix("❯ ") {
            if focus.replace(index).is_some() {
                return None;
            }
            *label = text;
        }
    }
    Some((labels, focus?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHOOSE: &str = "This session belongs to another account\n\
        Started as before@example.invalid\nLogged in as after@example.invalid\n\
        Exit Claude Code\nChange login\n❯ Copy to after@example.invalid and continue\n\
        enter to confirm · esc to exit";

    fn dialog(text: &str) -> Option<Dialog> {
        read(&text.lines().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn ownership_menu_needs_the_same_login_and_one_focused_option() {
        assert!(matches!(
            dialog(CHOOSE),
            Some(Dialog::Choose { login, focused: 2 }) if login == "after@example.invalid"
        ));
        for incomplete in [
            CHOOSE.replace("Copy to after", "Copy to elsewhere"),
            CHOOSE.replace("Change login", "❯ Change login"),
            CHOOSE.replace("enter to confirm · esc to exit", ""),
            format!("{CHOOSE}\n{CHOOSE}"),
        ] {
            assert!(matches!(dialog(&incomplete), Some(Dialog::Unknown)));
        }
    }

    #[test]
    fn ownership_confirmation_needs_its_disclosure_and_live_footer() {
        let screen = format!(
            "Previous turn\n▔▔▔\nCopy this session to after@example.invalid?\n{DISCLOSURE}\n\
            Continue\n❯ Go Back\nenter to confirm · esc to cancel"
        );
        assert!(matches!(
            dialog(&screen),
            Some(Dialog::Confirm { login, focused: 1 }) if login == "after@example.invalid"
        ));
        assert!(matches!(
            dialog(&screen.replace(DISCLOSURE, "Different disclosure")),
            Some(Dialog::Unknown)
        ));
        assert!(dialog("How does a Claude Code account copy work?").is_none());
    }

    #[test]
    fn an_unanswered_owner_check_can_retry_but_a_sent_key_cannot() {
        let mut ownership = Ownership::default();
        ownership.observe(dialog(CHOOSE));
        let now = Instant::now();
        let later = now + Duration::from_secs(30);
        let login = "after@example.invalid";
        let first = ownership.begin_owner_check(now).unwrap();
        assert!(ownership.begin_owner_check(later).is_none());
        assert!(!ownership.finish_owner_check(None, now));
        assert!(
            ownership
                .begin_owner_check(later - Duration::from_millis(1))
                .is_none()
        );
        assert!(ownership.begin_owner_check(later).unwrap() == first);
        assert!(!ownership.finish_owner_check(Some("other@example.invalid"), later));
        assert!(
            ownership
                .begin_owner_check(later + Duration::from_secs(60))
                .is_none()
        );

        ownership.observe(None);
        ownership.observe(dialog(CHOOSE));
        assert!(ownership.begin_owner_check(now).is_some());
        ownership.observe(None);
        ownership.observe(dialog(CHOOSE));
        assert!(ownership.begin_owner_check(now).is_none());
        assert!(!ownership.finish_owner_check(Some(login), now));
        assert!(ownership.begin_owner_check(now).is_some());
        assert!(ownership.finish_owner_check(Some(login), now));
        ownership.sent_automatic_key(b"\r");
        assert!(ownership.begin_owner_check(later).is_none());
        ownership.copy_login = Some(login.into());
        assert!(ownership.begin_copy_check(login));
        assert!(!ownership.begin_copy_check(login));
        ownership.end_copy_check();
        assert!(ownership.begin_copy_check(login));
    }

    #[test]
    fn a_copy_check_needs_both_answers_for_the_same_login() {
        for login in ["after@example.invalid", "other@example.invalid"] {
            let mut ownership = Ownership::default();
            ownership.observe(dialog(CHOOSE));
            assert!(ownership.waiting());
            ownership.answered(b"\r");
            let confirm = format!(
                "Copy this session to {login}?\n{DISCLOSURE}\n❯ Continue\nGo Back\n\
                 enter to confirm · esc to cancel"
            );
            ownership.observe(dialog(&confirm));
            assert!(!ownership.begin_copy_check(login));
            ownership.answered(b"\r");
            ownership.observe(None);
            let same_login = login == "after@example.invalid";
            assert_eq!(ownership.waiting(), same_login);
            assert_eq!(ownership.begin_copy_check(login), same_login);
            assert!(!ownership.begin_copy_check(login));
        }
    }
}
