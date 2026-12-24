//! What the person reads when the core itself stops an agent (accounts.md 4.4).

use super::Language;
use crate::wire::accounts::LimitGateKind;

/// Why the core stopped an agent.
pub(crate) enum Stopped<'a> {
    /// A bound of the account, and its percentage.
    Gate(LimitGateKind, u8, &'a str),
    /// The account left the project's plan; `None` when the person removed it from adehq.
    Removed(Option<&'a str>),
    /// The client stood at its limit, and the plan had no account for it.
    NoSuccessor,
}

impl Stopped<'_> {
    pub(crate) fn text(&self, goes_on: bool, language: Language) -> String {
        let why = match language {
            Language::English => self.english(),
            Language::Russian => self.russian(),
        };
        let next = match (self, goes_on, language) {
            (Self::Removed(_), _, Language::English) => {
                "It does not go on by itself: start it on another account."
            }
            (Self::Removed(_), _, Language::Russian) => {
                "Сам не продолжит: запустите его на другом аккаунте."
            }
            (_, true, Language::English) => "adehq goes on by itself when there is room.",
            (_, true, Language::Russian) => "adehq продолжит сам, когда появится место.",
            (_, false, Language::English) => {
                "It does not go on by itself: start it again when there is room."
            }
            (_, false, Language::Russian) => {
                "Сам не продолжит: запустите его снова, когда появится место."
            }
        };
        format!("{why}. {next}")
    }

    fn english(&self) -> String {
        use LimitGateKind as Gate;
        let why = match self {
            Self::NoSuccessor => {
                return "Stopped at the account limit: the project plan has no eligible successor"
                    .into();
            }
            Self::Gate(Gate::Ceiling, limit, label) => {
                format!("{label} reached its {limit}% ceiling")
            }
            Self::Gate(Gate::ProjectShare | Gate::FiveHourShare, limit, label) => {
                format!("the project reached its {limit}% share of {label}")
            }
            Self::Gate(Gate::OverflowMaximum, limit, label) => {
                format!("{label} exceeded the {limit}% overflow maximum")
            }
            Self::Gate(Gate::VendorLimit, _, label) => format!("{label} reached its vendor limit"),
            Self::Removed(Some(label)) => format!("{label} left the project account plan"),
            Self::Removed(None) => "this role's account was removed from adehq".into(),
        };
        format!("Stopped at the end of its turn: {why}")
    }

    fn russian(&self) -> String {
        use LimitGateKind as Gate;
        let why = match self {
            Self::NoSuccessor => {
                return "Остановлен: лимит исчерпан, в плане проекта нет подходящего аккаунта"
                    .into();
            }
            Self::Gate(Gate::Ceiling, limit, label) => {
                format!("на аккаунте {label} достигнут потолок {limit}%")
            }
            Self::Gate(Gate::ProjectShare | Gate::FiveHourShare, limit, label) => {
                format!("проект израсходовал свою долю {limit}% аккаунта {label}")
            }
            Self::Gate(Gate::OverflowMaximum, limit, label) => {
                format!("на резервном аккаунте {label} превышен порог {limit}%")
            }
            Self::Gate(Gate::VendorLimit, _, label) => {
                format!("лимит аккаунта {label} исчерпан")
            }
            Self::Removed(Some(label)) => format!("аккаунт {label} убран из плана проекта"),
            Self::Removed(None) => "аккаунт этой роли удалён из adehq".into(),
        };
        format!("Остановлен в конце хода: {why}")
    }
}
