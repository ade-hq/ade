//! Each notice in both languages of the interface, by the text that goes out.

use std::{collections::BTreeMap, fs};

use super::*;
use crate::{
    pty::lifecycle::finish_sandbox,
    store::Store,
    tasks::ended::AfterStop,
    wire::{
        accounts::{LimitGateKind, PaidElsewhere},
        agents::AccountClient,
        control::{ControlApproval, ControlApprovalState, ControlRequester},
        session::{RestoreEntry, RestoreOutcome},
        terminals::{RestartObstacle, WaitReason, Waits},
    },
};

/// Saves the language as the window does.
pub(super) fn save(service: &Service, language: &str) {
    let paths = service.platform.paths.as_ref();
    let file = paths.dirs().state.join("ui-settings.json");
    records::save_json(paths, &file, &json!({"language": language})).unwrap();
}

struct Core {
    service: Arc<Service>,
    store: Store,
    _root: tempfile::TempDir,
}

impl Core {
    /// Its desktop switch is on, and `prepare` can change the service before it is shared.
    fn start(prepare: impl FnOnce(&mut Service)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fake = ade_platform::fake::FakeConfig::new(root.path());
        let (platform, _) = ade_platform::fake::platform(fake).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let projects = platform.paths.canonicalize(root.path()).unwrap();
        let mut service = Service::new(
            platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            crate::pty::Manager::new(524_288, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        service.notifications.desktop_capture = Some(Mutex::default());
        prepare(&mut service);
        let core = Self {
            service: Arc::new(service),
            store,
            _root: root,
        };
        core.switch(true, false);
        core
    }

    fn switch(&self, desktop: bool, telegram: bool) {
        let channels = Channels { desktop, telegram };
        self.service
            .notifications
            .configure(&self.service, channels)
            .unwrap();
    }

    /// What the desktop was given since the last look.
    fn shown(&self) -> Vec<Shown> {
        let shown = self.service.notifications.desktop_capture.as_ref();
        std::mem::take(&mut *shown.unwrap().lock().unwrap())
    }

    /// `send` makes one notice: its title, text and link words in English, then in Russian.
    fn says(&self, expected: [[&str; 3]; 2], send: impl Fn(&Arc<Service>)) {
        for (language, [title, text, label]) in ["en", "ru"].into_iter().zip(expected) {
            save(&self.service, language);
            send(&self.service);
            let shown = self.shown();
            let [(shown_title, shown_text, shown_label)] = shown.as_slice() else {
                panic!("one notice in {language}: {shown:?}");
            };
            assert_eq!(
                (shown_title.as_str(), shown_text.as_str(), *shown_label),
                (title, text, Some(label))
            );
        }
    }

    /// The same for a notice of the agent "Role" in "Project" that opens its tab.
    fn tab_says(&self, [english, russian]: [&str; 2], send: impl Fn(&Arc<Service>)) {
        let title = "Project · Role";
        self.says(
            [
                [title, english, "Open terminal"],
                [title, russian, "Открыть терминал"],
            ],
            send,
        );
    }
}

fn waits() -> Message {
    Message {
        project: "Project".into(),
        agent: "Role".into(),
        link: None,
    }
}

#[test]
fn a_saved_language_wins_over_the_machine_and_without_one_the_machine_decides() {
    let core = Core::start(|_| {});
    let machine = Language::of(None, ade_platform::interface_locale().as_deref());
    for (saved, language) in [
        (None, machine),
        (Some("ru"), Language::Russian),
        (Some("en"), Language::English),
        (Some("system"), machine),
    ] {
        if let Some(saved) = saved {
            save(&core.service, saved);
        }
        core.service
            .notifications
            .dispatch(&core.service, Reason::Input, waits());
        let expected = match language {
            Language::English => "Waiting for your input",
            Language::Russian => "Ждёт вашего сообщения",
        };
        assert_eq!(core.shown()[0].1, expected, "{saved:?}");
    }
}

#[test]
fn a_tab_without_a_role_tells_what_its_client_reports() {
    let core = Core::start(|_| {});
    for (reason, texts) in [
        (
            Reason::Input,
            ["Waiting for your input", "Ждёт вашего сообщения"],
        ),
        (
            Reason::Approval,
            ["Needs your permission", "Нужно ваше разрешение"],
        ),
        (
            Reason::NoOutput,
            [
                "No terminal output for 5 minutes. Check whether the agent needs input.",
                "В терминале 5 минут нет вывода. Проверьте, не ждёт ли агент ответа.",
            ],
        ),
        (
            Reason::Limit,
            [
                "The agent reached its usage or rate limit",
                "Агент исчерпал лимит или превысил частоту запросов",
            ],
        ),
    ] {
        core.tab_says(texts, |service| {
            service.notifications.dispatch(service, reason, waits());
        });
    }
}

#[test]
fn an_approval_without_a_project_is_named_after_adehq() {
    let core = Core::start(|_| {});
    let at = "2026-12-24T10:00:00.000Z";
    let card = ControlApproval {
        id: uuid::Uuid::now_v7().to_string(),
        project_id: None,
        requester: ControlRequester::Cli { session: None },
        op: "role.stop".into(),
        reasons: Vec::new(),
        subject: Default::default(),
        state: ControlApprovalState::Pending,
        created_at: at.into(),
        expires_at: at.into(),
        decided_at: None,
    };
    core.says(
        [
            ["adehq · CLI", "Needs your permission", "Open the request"],
            ["adehq · CLI", "Нужно ваше разрешение", "Открыть запрос"],
        ],
        |service| {
            service
                .notifications
                .control_approval(service, &core.store, &card);
        },
    );
}

/// Event: an account shows room again with no announced reset over, or the limit refuses once more
/// after that room, and the person would look for a reset that never happened.
#[test]
fn a_wait_after_room_says_room_and_not_a_reset() {
    let core = Core::start(|_| {});
    for (by_room, obstacle, paid_elsewhere, [english, russian]) in [
        (
            false,
            Some(RestartObstacle::Metered),
            Some(PaidElsewhere::unnamed()),
            [
                "The limit has reset, start the agent yourself",
                "Лимит сброшен, запустите агента сами",
            ],
        ),
        (
            true,
            Some(RestartObstacle::Metered),
            Some(PaidElsewhere::unnamed()),
            [
                "The limit has room again, start the agent yourself",
                "Лимит снова свободен, запустите агента сами",
            ],
        ),
        (
            false,
            Some(RestartObstacle::Metered),
            Some(PaidElsewhere::by_key()),
            [
                "The limit has reset, but the agent did not go on: write to it",
                "Лимит сброшен, но агент не продолжил: напишите ему",
            ],
        ),
        (
            true,
            None,
            None,
            [
                "The limit has room again, but the agent did not go on: write to it",
                "Лимит снова свободен, но агент не продолжил: напишите ему",
            ],
        ),
        (
            true,
            Some(RestartObstacle::LimitRefusedAgain),
            None,
            [
                "The limit refused again, write to the agent",
                "Лимит отказал снова, напишите агенту",
            ],
        ),
        (
            false,
            None,
            None,
            [
                "The limit has reset, but the agent did not go on: write to it",
                "Лимит сброшен, но агент не продолжил: напишите ему",
            ],
        ),
    ] {
        let wait = Waits {
            id: "limit_reset:1:1796720400000".into(),
            reason: WaitReason::LimitReset,
            since: "2026-12-24T10:00:00.000Z".into(),
            obstacle,
            paid_elsewhere,
            by_room,
        };
        core.says(
            [
                ["Project · Role", english, "Open in Overview"],
                ["Project · Role", russian, "Открыть в «Обзоре»"],
            ],
            |service| {
                let who = ("Project", "Role");
                service
                    .notifications
                    .wait_began(service, &wait, who, "terminal");
            },
        );
    }
}

#[test]
fn another_payer_asks_for_a_decision() {
    let core = Core::start(|_| {});
    core.says(
        [
            [
                "Role, Project",
                "Work may not be on the subscription: decide whether the agent goes on",
                "Open terminal",
            ],
            [
                "Role, Project",
                "Работа может идти не по подписке: решите, продолжать ли агенту",
                "Открыть терминал",
            ],
        ],
        |service| {
            let (who, tab) = (("Project", "Role"), ("terminal", "project"));
            service.notifications.payer_changed(service, who, tab);
        },
    );
}

#[test]
fn a_stop_of_the_core_says_why() {
    use LimitGateKind::{Ceiling, FiveHourShare, OverflowMaximum, ProjectShare, VendorLimit};
    let core = Core::start(|_| {});
    let after = AfterStop {
        no_account: false,
        goes_on: false,
        until: None,
        unanswered: None,
    };
    let share = [
        "Stopped at the end of its turn: the project reached its 30% limit on Work",
        "Остановлен в конце хода: проект исчерпал свой предел 30\u{a0}% на аккаунте Work",
    ];
    let again = [
        "start it again when there is room",
        "запустите его снова, когда появится место",
    ];
    let elsewhere = [
        "start it on another account",
        "запустите его на другом аккаунте",
    ];
    for (why, [english, russian], [then, then_russian]) in [
        (
            Stopped::Gate(Ceiling, 90, "Work"),
            [
                "Stopped at the end of its turn: Work reached its 90% ceiling",
                "Остановлен в конце хода: на аккаунте Work достигнут потолок 90\u{a0}%",
            ],
            again,
        ),
        (Stopped::Gate(ProjectShare, 30, "Work"), share, again),
        (Stopped::Gate(FiveHourShare, 30, "Work"), share, again),
        (
            Stopped::Gate(OverflowMaximum, 80, "Work"),
            [
                "Stopped at the end of its turn: Work exceeded the 80% overflow maximum",
                "Остановлен в конце хода: на резервном аккаунте Work превышен порог 80\u{a0}%",
            ],
            again,
        ),
        (
            Stopped::Gate(LimitGateKind::ProjectThreshold, 99, "Work"),
            [
                "Stopped at the end of its turn: Work reached the project's threshold, 99%",
                "Остановлен в конце хода: аккаунт Work дошёл до порога проекта, 99\u{a0}%",
            ],
            again,
        ),
        (
            Stopped::Gate(VendorLimit, 100, "Work"),
            [
                "Stopped at the end of its turn: Work reached its vendor limit",
                "Остановлен в конце хода: лимит аккаунта Work исчерпан",
            ],
            again,
        ),
        (
            Stopped::Removed(Some("Work")),
            [
                "Stopped at the end of its turn: Work left the project account plan",
                "Остановлен в конце хода: аккаунт Work убран из плана проекта",
            ],
            elsewhere,
        ),
        (
            Stopped::Removed(None),
            [
                "Stopped at the end of its turn: this role's account was removed from adehq",
                "Остановлен в конце хода: аккаунт этой роли удалён из adehq",
            ],
            elsewhere,
        ),
        (
            Stopped::NoSuccessor,
            [
                "Stopped at the account limit: the project plan has no account to move to",
                "Остановлен на лимите аккаунта: в плане проекта нет аккаунта для переноса",
            ],
            again,
        ),
    ] {
        let english = format!("{english}. It does not go on by itself: {then}.");
        let russian = format!("{russian}. Сам не продолжит: {then_russian}.");
        core.tab_says([&english, &russian], |service| {
            service.notifications.agent_stopped(
                service,
                ("Project", "Role"),
                ("terminal", "project"),
                &why,
                &after,
            );
        });
    }
}

#[test]
fn a_stop_that_ended_a_command_says_so_between_its_reason_and_what_follows() {
    let core = Core::start(|_| {});
    let after = AfterStop {
        no_account: false,
        goes_on: false,
        until: None,
        unanswered: None,
    };
    let why = Stopped::Gate(LimitGateKind::Ceiling, 90, "Work");
    let words = [
        "Stopped at the end of its turn: Work reached its 90% ceiling. Its background command had \
         not finished and was ended. It does not go on by itself: start it again when there is \
         room.",
        "Остановлен в конце хода: на аккаунте Work достигнут потолок 90\u{a0}%. Его фоновая команда не \
         успела закончиться и прервана. Сам не продолжит: запустите его снова, когда появится \
         место.",
    ];
    core.tab_says(words, |service| {
        service.notifications.agent_stopped(
            service,
            ("Project", "Role"),
            ("terminal", "project"),
            &Stopped::WithCommand(&why),
            &after,
        );
    });
}

fn back(title: &str, account: Option<&str>, outcome: RestoreOutcome) -> RestoreEntry {
    let id = || uuid::Uuid::now_v7().to_string();
    RestoreEntry {
        role_id: id(),
        project_id: id(),
        terminal_id: id(),
        generation: 1,
        title: title.into(),
        client: AccountClient::Codex,
        account_label: account.map(str::to_owned),
        outcome,
    }
}

#[test]
fn restored_agents_are_counted_in_the_forms_of_each_language() {
    use RestoreOutcome::{Continued, Interrupted, Removed, StartedNew, WaitingLimit};
    let core = Core::start(|_| {});
    let waiting = WaitingLimit { resets_at: None };
    for (count, outcome, english, russian) in [
        (
            1,
            Continued,
            "Restored 1 agent: 1 resumed",
            "Восстановлен 1 агент: 1 продолжает",
        ),
        (
            2,
            Continued,
            "Restored 2 agents: 2 resumed",
            "Восстановлено 2 агента: 2 продолжают",
        ),
        (
            5,
            Continued,
            "Restored 5 agents: 5 resumed",
            "Восстановлено 5 агентов: 5 продолжают",
        ),
        (
            11,
            Continued,
            "Restored 11 agents: 11 resumed",
            "Восстановлено 11 агентов: 11 продолжают",
        ),
        (
            21,
            Continued,
            "Restored 21 agents: 21 resumed",
            "Восстановлен 21 агент: 21 продолжает",
        ),
        (
            1,
            Interrupted,
            "Restored 1 agent: 1 interrupted",
            "Восстановлен 1 агент: 1 прерван",
        ),
        (
            2,
            Interrupted,
            "Restored 2 agents: 2 interrupted",
            "Восстановлено 2 агента: 2 прерваны",
        ),
        (
            1,
            waiting.clone(),
            "Restored 1 agent: 1 waiting for a limit reset",
            "Восстановлен 1 агент: 1 ждёт сброса лимита",
        ),
        (
            2,
            waiting,
            "Restored 2 agents: 2 waiting for a limit reset",
            "Восстановлено 2 агента: 2 ждут сброса лимита",
        ),
        (
            1,
            StartedNew,
            "Restored 1 agent: 1 started anew",
            "Восстановлен 1 агент: 1 начал заново",
        ),
        (
            2,
            StartedNew,
            "Restored 2 agents: 2 started anew",
            "Восстановлено 2 агента: 2 начали заново",
        ),
        (
            1,
            Removed,
            "Restored 0 agents: 1 skipped",
            "Восстановлено 0 агентов: пропущено 1",
        ),
    ] {
        let entries: Vec<_> = (0..count)
            .map(|_| back("Role", None, outcome.clone()))
            .collect();
        for (language, title) in [("en", english), ("ru", russian)] {
            save(&core.service, language);
            core.service
                .notifications
                .window_restored(&core.service, &entries);
            let shown = core.shown();
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].0, title);
        }
    }
}

#[test]
fn each_restored_agent_has_a_line_with_what_became_of_it() {
    let core = Core::start(|_| {});
    // The middle of a month, so that it is January in every time zone.
    let reset = "2027-01-15T12:00:00Z";
    let limit = |resets_at: Option<&str>| RestoreOutcome::WaitingLimit {
        resets_at: resets_at.map(str::to_owned),
    };
    let entries = [
        back("One", None, RestoreOutcome::Continued),
        back("Two", None, RestoreOutcome::Interrupted),
        back("Three", Some("Work"), limit(Some(reset))),
        back("Four", None, limit(None)),
        back("Five", None, RestoreOutcome::StartedNew),
        back("Six", None, RestoreOutcome::Removed),
        back("Seven", None, RestoreOutcome::Unavailable),
    ];
    let at = chrono::DateTime::parse_from_rfc3339(reset)
        .unwrap()
        .with_timezone(&chrono::Local);
    let (day, time) = (at.format("%-d"), at.format("%H:%M"));
    let english = format!(
        "One: session resumed\n\
         Two: interrupted mid-turn; continue when ready\n\
         Three: waiting for the account limit to reset (Work) at {day} Jan {time}. After the reset, press Start\n\
         Four: waiting for the account limit to reset. After the reset, press Start\n\
         Five: started a new session: adehq cannot resume sessions with this version of Codex\n\
         Six: role or project removed\n\
         Seven: could not restore the session"
    );
    let russian = format!(
        "One: сессия возобновлена\n\
         Two: остановлен посреди работы, продолжите, когда нужно\n\
         Three: ждёт сброса лимита (Work), {day} янв., {time}. После сброса нажмите «Запустить»\n\
         Four: ждёт сброса лимита. После сброса нажмите «Запустить»\n\
         Five: начата новая сессия, adehq не поддерживает возобновление с этой версией Codex\n\
         Six: роль или проект удалены\n\
         Seven: не удалось восстановить сессию"
    );
    core.says(
        [
            [
                "Restored 5 agents: 1 resumed, 1 interrupted, 2 waiting for a limit reset, \
                 1 started anew, 2 skipped",
                &english,
                "Open terminal",
            ],
            [
                "Восстановлено 5 агентов: 1 продолжает, 1 прерван, 2 ждут сброса лимита, \
                 1 начал заново, пропущено 2",
                &russian,
                "Открыть терминал",
            ],
        ],
        |service| service.notifications.window_restored(service, &entries),
    );
}

/// Nobody knows the limit of these accounts, so adehq has not started their agents.
#[test]
fn an_agent_whose_limit_is_unknown_is_not_counted_as_restored() {
    let core = Core::start(|_| {});
    let entries = [
        back("One", None, RestoreOutcome::Continued),
        back("Two", Some("Work"), RestoreOutcome::LimitUnknown),
        back("Three", None, RestoreOutcome::LimitUnknown),
    ];
    core.says(
        [
            [
                "Restored 1 agent: 1 resumed, 2 not started: limit unknown",
                "One: session resumed\n\
                 Two: could not check the limit (Work). Press Start to try again\n\
                 Three: could not check the limit. Press Start to try again",
                "Open terminal",
            ],
            [
                "Восстановлен 1 агент: 1 продолжает, 2 не запущены: лимит неизвестен",
                "One: сессия возобновлена\n\
                 Two: не удалось узнать лимит (Work). Нажмите «Запустить», чтобы попробовать ещё раз\n\
                 Three: не удалось узнать лимит. Нажмите «Запустить», чтобы попробовать ещё раз",
                "Открыть терминал",
            ],
        ],
        |service| service.notifications.window_restored(service, &entries),
    );
    core.says(
        [
            [
                "Restored 0 agents: 1 not started: limit unknown",
                "Two: could not check the limit (Work). Press Start to try again",
                "Open terminal",
            ],
            [
                "Восстановлено 0 агентов: 1 не запущен: лимит неизвестен",
                "Two: не удалось узнать лимит (Work). Нажмите «Запустить», чтобы попробовать ещё раз",
                "Открыть терминал",
            ],
        ],
        |service| service.notifications.window_restored(service, &entries[1..2]),
    );
}

/// `control.recovery.reasons` in the window's dictionary.
fn window_reasons(dictionary: &str) -> BTreeMap<&str, &str> {
    let (before, after) = dictionary.split_once("crash_budget:").unwrap();
    let start = before.rfind("reasons: {").unwrap();
    let end = dictionary.len() - after.len() + after.find("} as Record<string, string>").unwrap();
    regex::Regex::new(r#"(\w+):\s+"([^"]+)""#)
        .unwrap()
        .captures_iter(&dictionary[start..end])
        .map(|found| {
            let (_, [code, words]) = found.extract();
            (code, words)
        })
        .collect()
}

#[test]
fn a_failed_recovery_gives_the_reason_in_the_words_of_the_window_and_never_a_code() {
    /// Only a recovery that was called off, or one attempt of it, has these: no notice.
    const UNTOLD: [&str; 12] = [
        "stopped",
        "removed",
        "reaped",
        "superseded",
        "authority_changed",
        "policy_off",
        "outside_authority",
        "core_restart",
        "ended",
        "policy_removed",
        "role_removed",
        "tab_missing",
    ];
    let core = Core::start(|_| {});
    let failed = |code: Option<&str>, texts: [&str; 2]| {
        core.tab_says(texts, |service| {
            let names = (Some("Project".into()), Some("Role".into()));
            let client = Some(AccountClient::ClaudeCode);
            service
                .notifications
                .recovery_failed(service, names, code, client, None);
        });
    };
    let bare = [
        "Not recovered. Resume it when ready.",
        "Не восстановлен. Возобновите его, когда нужно.",
    ];

    let english = window_reasons(include_str!("../../../../../ui/src/i18n/en.ts"));
    let russian = window_reasons(include_str!("../../../../../ui/src/i18n/ru.ts"));
    assert!(english.keys().eq(russian.keys()));
    assert!(UNTOLD.iter().all(|code| english.contains_key(code)));
    for (code, english) in &english {
        if UNTOLD.contains(code) {
            failed(Some(code), bare);
            continue;
        }
        if *code == "handover_transcript_unavailable" {
            failed(
                Some(code),
                [
                    "Not recovered: the previous conversation could not be read. Restart the agent with a new session.",
                    "Не восстановлен: прежний разговор не удалось прочитать. Перезапустите агента с новой сессией.",
                ],
            );
            continue;
        }
        let (en_end, ru_end) = if matches!(*code, "not_resumable" | "unsupported_resume") {
            (
                "Restart the agent with a new session.",
                "Перезапустите агента с новой сессией.",
            )
        } else if *code == "client_not_installed" {
            (
                "Install it, then press Start.",
                "Установите его и нажмите «Запустить».",
            )
        } else if *code == "extra_charges_unchecked" {
            ("Start the agent yourself.", "Запустите агента сами.")
        } else {
            ("Resume it when ready.", "Возобновите его, когда нужно.")
        };
        failed(
            Some(code),
            [
                &format!(
                    "Not recovered: {}. {en_end}",
                    english.replace("{client}", "Claude Code")
                ),
                &format!(
                    "Не восстановлен: {}. {ru_end}",
                    russian[code].replace("{client}", "Claude Code")
                ),
            ],
        );
    }

    // A recovery can also end with the code of an error, or with a reason that only the core has.
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/core-ipc/common.schema.json"
    ))
    .unwrap();
    let errors: Vec<_> = schema["$defs"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| name.contains("ErrorCode"))
        .filter_map(|(_, codes)| codes["enum"].as_array())
        .flatten()
        .map(|code| code.as_str().unwrap())
        .filter(|code| !english.contains_key(code))
        .collect();
    assert!(errors.contains(&"internal"));
    for code in errors.into_iter().chain(["pending", "unknown"]) {
        failed(Some(code), bare);
    }
    failed(None, bare);
}

#[test]
fn every_named_recovery_end_reason_has_words_in_both_languages() {
    use crate::{
        supervisor::{duty::failed_recovery_letter, recovery_reason::RecoveryEndReason},
        wire::agents::RecoveryCause,
    };

    let languages = [
        (
            "en",
            Language::English,
            include_str!("../../../../../ui/src/i18n/en.ts"),
            "the agent program was not found on the computer",
        ),
        (
            "ru",
            Language::Russian,
            include_str!("../../../../../ui/src/i18n/ru.ts"),
            "программа агента не найдена на компьютере",
        ),
    ];
    let core = Core::start(|_| {});
    let notice = |code, client| {
        core.service.notifications.recovery_failed(
            &core.service,
            (Some("Project".into()), Some("Role".into())),
            Some(code),
            client,
            None,
        );
        let mut shown = core.shown();
        assert_eq!(shown.len(), 1, "{code}: {shown:?}");
        shown.pop().unwrap().1
    };
    let client = AccountClient::Codex;
    let mut missing = Vec::new();
    for (locale, language, dictionary, _) in languages {
        save(&core.service, locale);
        let window = window_reasons(dictionary);
        for (reason, sends_notice) in RecoveryEndReason::NAMED {
            let code = reason.code();
            let screen = window
                .get(code)
                .filter(|words| !words.trim().is_empty())
                .map(|words| words.replace("{client}", client_name(client)));
            if let Some(screen) = &screen {
                assert!(
                    !screen.contains('{'),
                    "{code} on screen in {locale}: {screen}"
                );
            } else {
                missing.push(format!("{code} missing on screen in {language:?}"));
            }
            if !*sends_notice {
                continue;
            }
            let message = notice(code, Some(client));
            assert!(
                !message.contains('{'),
                "{code} in notice in {locale}: {message}"
            );
            if let Some(screen) = &screen {
                if !message.contains(&format!(": {screen}.")) {
                    missing.push(format!(
                        "{code} missing in notice in {language:?}: {message}"
                    ));
                }
            } else if crate::notifications::recovery_words(code, language, Some(client)).is_none() {
                missing.push(format!("{code} missing in notice in {language:?}"));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));

    for (locale, language, dictionary, fallback) in languages {
        save(&core.service, locale);
        assert!(dictionary.contains(&format!("missingAgentProgram: \"{fallback}\"")));
        let code = "client_not_installed";
        let message = notice(code, None);
        let expected = match language {
            Language::English => {
                "Not recovered: The agent program was not found on the computer. Install it, then press Start."
            }
            Language::Russian => {
                "Не восстановлен: Программа агента не найдена на компьютере. Установите её и нажмите «Запустить»."
            }
        };
        assert_eq!(message, expected);
    }

    assert_eq!(Language::chosen(&core.service), Language::Russian);
    let english_window = window_reasons(languages[0].2);
    for (reason, sends_notice) in RecoveryEndReason::NAMED {
        if !*sends_notice {
            continue;
        }
        let code = reason.code();
        let words = english_window[code].replace("{client}", client_name(client));
        let letter = failed_recovery_letter("Role", RecoveryCause::Crash, code, Some(client));
        assert!(!letter.contains('{'), "{code} in letters: {letter}");
        assert_eq!(
            letter,
            format!("Role was not recovered after a crash: {words}."),
            "{code}"
        );
    }

    let forwarded = RecoveryEndReason::from_error_code("internal");
    assert!(matches!(&forwarded, RecoveryEndReason::Forwarded(_)));
    assert_eq!(
        failed_recovery_letter("Role", RecoveryCause::Crash, forwarded.code(), None),
        "Role was not recovered after a crash: internal."
    );
    assert_eq!(
        failed_recovery_letter("Role", RecoveryCause::Crash, "client_not_installed", None),
        "Role was not recovered after a crash: the agent program was not found on the computer."
    );
}

#[test]
fn a_recovery_notice_names_only_the_successors_that_need_a_charge_answer() {
    use crate::wire::agents::RecoverySuccessorCharges;

    let core = Core::start(|_| {});
    for (possible, unchecked, en, ru) in [
        (
            &["A"][..],
            &[][..],
            "extra charges are possible on “A”",
            "на «A» возможна доплата",
        ),
        (
            &[][..],
            &["B"][..],
            "it was not checked whether “B” can have extra charges",
            "возможна ли доплата на «B», не проверено",
        ),
        (
            &["A", "B"][..],
            &[][..],
            "extra charges are possible on “A” and “B”",
            "на «A» и «B» возможна доплата",
        ),
        (
            &["A", "B", "C"][..],
            &[][..],
            "extra charges are possible on “A”, “B” and 1 more",
            "на «A», «B» и ещё 1 возможна доплата",
        ),
        (
            &["A"][..],
            &["B"][..],
            "extra charges are possible on “A” and were not checked on “B”",
            "на «A» возможна доплата, на «B» она не проверена",
        ),
    ] {
        let named = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let charges =
            RecoverySuccessorCharges::from_names(named(possible), named(unchecked)).unwrap();
        let english = format!(
            "The agent was not restored: it could not be confirmed that a subscription pays for the previous conversation, and {en}. Start the agent yourself."
        );
        let russian = format!(
            "Агент не восстановлен: не удалось подтвердить, что за прежний разговор платит подписка, а {ru}. Запустите агента сами."
        );
        core.says(
            [
                ["Role, Project", &english, "Open terminal"],
                ["Role, Project", &russian, "Открыть терминал"],
            ],
            |service| {
                service.notifications.recovery_successor_charges(
                    service,
                    (Some("Project".into()), Some("Role".into())),
                    &charges,
                    None,
                )
            },
        );
    }
}

#[test]
fn a_failed_recovery_offers_a_new_session_only_when_it_cannot_resume() {
    let core = Core::start(|_| {});
    for (code, texts) in [
        (
            "not_resumable",
            [
                "Not recovered: the session cannot be resumed. Restart the agent with a new session.",
                "Не восстановлен: сессию нельзя возобновить. Перезапустите агента с новой сессией.",
            ],
        ),
        (
            "unsupported_resume",
            [
                "Not recovered: the agent program cannot resume this session. Restart the agent with a new session.",
                "Не восстановлен: программа агента не может возобновить эту сессию. Перезапустите агента с новой сессией.",
            ],
        ),
        (
            "attempts",
            [
                "Not recovered: three attempts failed. Resume it when ready.",
                "Не восстановлен: три попытки не удались. Возобновите его, когда нужно.",
            ],
        ),
    ] {
        core.tab_says(texts, |service| {
            let names = (Some("Project".into()), Some("Role".into()));
            service
                .notifications
                .recovery_failed(service, names, Some(code), None, None);
        });
    }
}

#[test]
fn a_failed_recovery_without_records_names_adehq_and_a_role() {
    let core = Core::start(|_| {});
    core.says(
        [
            [
                "adehq · A role",
                "Not recovered: three attempts failed. Resume it when ready.",
                "Open terminal",
            ],
            [
                "adehq · Роль",
                "Не восстановлен: три попытки не удались. Возобновите его, когда нужно.",
                "Открыть терминал",
            ],
        ],
        |service| {
            let names = (None, None);
            service
                .notifications
                .recovery_failed(service, names, Some("attempts"), None, None);
        },
    );
}

/// What the sandbox of one tab left in a generation.
fn sandbox(service: &Service, generation: u64) -> PathBuf {
    let states = service.platform.paths.dirs().state.join("worktree-sandbox");
    let state = states.join("tab").join(generation.to_string());
    fs::create_dir_all(state.join("home")).unwrap();
    state
}

#[test]
fn settings_a_sandbox_left_apart_are_told_by_the_desktop_while_its_switch_is_on() {
    let core = Core::start(|_| {});
    let service = &core.service;
    let home = service.platform.paths.home();
    let changed = |value: &str| json!({"projects": {"/main": {"key": value}}}).to_string();
    fs::create_dir_all(home).unwrap();
    fs::write(home.join(".claude.json"), changed("outside")).unwrap();
    // Generation 1 left a file that cannot be read, the others a conflict each.
    fs::write(sandbox(service, 1).join("projects.json"), "{").unwrap();
    for generation in 2..=4 {
        let state = sandbox(service, generation);
        fs::write(state.join("projects.json"), r#"["/main","/work"]"#).unwrap();
        fs::write(state.join("base"), changed("before")).unwrap();
        fs::write(state.join("home/.claude.json"), changed("inside")).unwrap();
    }

    let told = |language: &str, generation: u64| {
        save(service, language);
        finish_sandbox(service, "tab", generation);
        core.shown()
    };
    let notice = |text: &str| -> Vec<Shown> { vec![("adehq".to_owned(), text.to_owned(), None)] };
    for (language, conflict, unread, both) in [
        (
            "en",
            2,
            "Could not merge Claude Code settings. adehq kept the private copy.",
            "Claude Code settings changed both inside and outside the sandbox (/work): key (/main)",
        ),
        (
            "ru",
            3,
            "Не удалось объединить настройки Claude Code. adehq сохранил отдельную копию.",
            "Настройки Claude Code изменились и в песочнице, и вне её (/work): key (/main)",
        ),
    ] {
        assert_eq!(told(language, 1), notice(unread));
        assert_eq!(told(language, conflict), notice(both));
    }

    core.switch(false, false);
    assert!(told("en", 1).is_empty());
    assert!(told("en", 4).is_empty());
    // The conflict itself is kept as before.
    assert!(sandbox(service, 4).join("conflicts.json").is_file());
}

#[test]
fn settings_a_sandbox_left_apart_are_named_with_the_entry_they_stand_in() {
    let core = Core::start(|_| {});
    let service = &core.service;
    let home = service.platform.paths.home();
    let changed = |value: &str| {
        let both = json!({"allowedTools": value, "mcpServers": value});
        json!({"projects": {"/main": both, "/work": {"allowedTools": value}}}).to_string()
    };
    fs::create_dir_all(home).unwrap();
    fs::write(home.join(".claude.json"), changed("outside")).unwrap();
    let state = sandbox(service, 1);
    fs::write(state.join("projects.json"), r#"["/main","/work"]"#).unwrap();
    fs::write(state.join("base"), changed("before")).unwrap();
    fs::write(state.join("home/.claude.json"), changed("inside")).unwrap();

    save(service, "ru");
    finish_sandbox(service, "tab", 1);
    assert_eq!(
        core.shown(),
        [(
            "adehq".to_owned(),
            "Настройки Claude Code изменились и в песочнице, и вне её (/work): \
             allowedTools, mcpServers (/main); allowedTools (/work)"
                .to_owned(),
            None
        )]
    );
    // The record of the conflict stays a list that a program reads.
    let index = fs::read(state.join("conflicts.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&index).unwrap(),
        json!({"/main": ["allowedTools", "mcpServers"], "/work": ["allowedTools"]})
    );
}

#[tokio::test]
async fn settings_a_sandbox_left_apart_stay_off_a_connected_chat() {
    let core = Core::start(|service| {
        let inner = service.notifications.inner.get_mut().unwrap();
        inner.settings.binding = Some(Binding {
            chat: 42,
            bot: 501,
            label: None,
        });
    });
    let service = &core.service;
    core.switch(true, true);
    fs::write(sandbox(service, 1).join("projects.json"), "{").unwrap();
    // A delivery to the chat takes its place before it starts.
    let deliveries = &service.notifications.telegram_deliveries;
    let free = deliveries.available_permits();
    finish_sandbox(service, "tab", 1);
    assert_eq!(core.shown().len(), 1);
    assert_eq!(deliveries.available_permits(), free);
    // Any other notice goes to both.
    service
        .notifications
        .dispatch(service, Reason::Input, waits());
    assert_eq!(core.shown().len(), 1);
    assert_eq!(deliveries.available_permits(), free - 1);
}

#[tokio::test]
async fn a_connected_chat_is_greeted_and_told_in_russian() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let core = Core::start(|service| service.notifications.telegram_origin = Some(origin));
    let service = &core.service;
    save(service, "ru");
    // A made-up token for the bot on loopback.
    let token = format!("{}:{}", 501, "language-fixture");
    service
        .platform
        .secrets
        .set(
            &SecretKey {
                account: TOKEN_ACCOUNT.into(),
            },
            "Fake bot",
            &SecretValue::new(token.as_bytes().to_vec()).unwrap(),
            Interaction::NotAllowed,
        )
        .unwrap();
    core.switch(false, true);
    service.notifications.connect(service).unwrap();

    let identity = json!({"id": 501, "username": "fixture_bot"});
    let (stream, _) = bot_request(&listener, &token, "getMe").await;
    bot_reply(stream, &identity).await;
    let (stream, _) = bot_request(&listener, &token, "getUpdates").await;
    let Pairing::Waiting { link } = service.notifications.status().pairing else {
        panic!("the core should publish the Start link before polling");
    };
    let (_, code) = link.split_once("?start=").unwrap();
    let start = json!({
        "update_id": 1,
        "message": {
            "chat": {"id": 42, "type": "private", "first_name": "Fixture"},
            "text": format!("/start {code}")
        }
    });
    bot_reply(stream, &json!([start])).await;
    let (stream, greeting) = bot_request(&listener, &token, "sendMessage").await;
    assert_eq!(
        greeting["text"],
        "Уведомления adehq подключены к этому чату."
    );
    bot_reply(stream, &json!({"message_id": 1})).await;

    service
        .notifications
        .dispatch(service, Reason::Input, waits());
    let (stream, _) = bot_request(&listener, &token, "getMe").await;
    bot_reply(stream, &identity).await;
    let (stream, sent) = bot_request(&listener, &token, "sendMessage").await;
    assert_eq!(sent["text"], "Project · Role\nЖдёт вашего сообщения");
    bot_reply(stream, &json!({"message_id": 2})).await;
}

#[test]
fn a_paid_work_approval_notice_explains_the_charge_in_both_languages() {
    use crate::wire::control::ControlApprovalReason;
    let core = Core::start(|_| {});
    let at = "2026-12-24T10:00:00.000Z";
    let card = ControlApproval {
        id: uuid::Uuid::now_v7().to_string(),
        project_id: None,
        requester: ControlRequester::Cli { session: None },
        op: "role.start".into(),
        reasons: vec![ControlApprovalReason::OverageAccount],
        subject: Default::default(),
        state: ControlApprovalState::Pending,
        created_at: at.into(),
        expires_at: at.into(),
        decided_at: None,
    };
    core.says(
        [
            [
                "adehq · CLI",
                "Paid work after the limit. When the subscription limit runs out, the agent can keep working for an extra charge if the account has enabled it.",
                "Open the request",
            ],
            [
                "adehq · CLI",
                "Платная работа после лимита. Когда лимит подписки кончается, агент может продолжить за отдельные деньги, если в аккаунте включена такая оплата.",
                "Открыть запрос",
            ],
        ],
        |service| service.notifications.control_approval(service, &core.store, &card),
    );
}

/// Event: the client of the only free account does not say who is signed in, when the agent stops
/// and for an hour after it.
#[test]
fn a_silent_client_is_named_with_the_next_question_and_after_the_last_one() {
    use chrono::{TimeZone, Utc};
    let now = Utc.with_ymd_and_hms(2026, 12, 24, 14, 0, 0).unwrap();
    let before_midnight = Utc.with_ymd_and_hms(2026, 12, 24, 23, 55, 0).unwrap();
    let last = super::super::stopped::not_moved;
    for (language, asks, asks_tomorrow, stays) in [
        (
            Language::English,
            "Claude Code did not say who is signed in. adehq will ask again at 14:05.",
            "Claude Code did not say who is signed in. adehq will ask again on Dec 25, 00:00.",
            "The agent did not move to another account: Claude Code did not say who is signed in \
             there. Start the agent yourself.",
        ),
        (
            Language::Russian,
            "Claude Code не ответил, кто вошёл в аккаунт. adehq спросит ещё раз в 14:05.",
            "Claude Code не ответил, кто вошёл в аккаунт. adehq спросит ещё раз 25 дек., 00:00.",
            "Агент не перешёл на другой аккаунт: Claude Code не ответил, кто в него вошёл. \
             Запустите агента сами.",
        ),
    ] {
        for (clock, expected) in [(now, asks), (before_midnight, asks_tomorrow)] {
            let after = AfterStop {
                no_account: true,
                goes_on: true,
                until: Some((clock + chrono::Duration::minutes(5)).to_rfc3339()),
                unanswered: Some(AccountClient::ClaudeCode),
            };
            let text = Stopped::NoSuccessor.text(&after, &clock, language);
            assert!(text.ends_with(expected), "{text}");
        }
        assert_eq!(last(AccountClient::ClaudeCode, language), stays);
    }
}

/// Event: a stopped agent did not go to the only other account. Its client has named a key, or the
/// installed Claude Code is too old or blocked. No name is at hand once the account is gone.
#[test]
fn an_account_that_waits_for_the_person_is_told_by_its_name() {
    use super::super::stopped::NotMoved;
    use crate::wire::accounts::ClientVersion;
    let named = Some("Work");
    for (why, english, russian) in [
        (
            NotMoved::Key(AccountClient::ClaudeCode, named),
            "The agent did not move to the account “Work”: Claude Code runs on an API key there, \
             and the key would pay. If that suits you, start the agent yourself.",
            "Агент не перешёл на аккаунт «Work»: Claude Code там работает по ключу API, и платить \
             будет ключ. Если это вам подходит, запустите агента сами.",
        ),
        (
            NotMoved::Key(AccountClient::Codex, named),
            "The agent did not move to the account “Work”: Codex runs on an API key there, and the \
             key would pay. If that suits you, start the agent yourself.",
            "Агент не перешёл на аккаунт «Work»: Codex там работает по ключу API, и платить будет \
             ключ. Если это вам подходит, запустите агента сами.",
        ),
        (
            NotMoved::Key(AccountClient::ClaudeCode, None),
            "The agent did not move to another account: Claude Code runs on an API key there, and \
             the key would pay. If that suits you, start the agent yourself.",
            "Агент не перешёл на другой аккаунт: Claude Code там работает по ключу API, и платить \
             будет ключ. Если это вам подходит, запустите агента сами.",
        ),
        (
            NotMoved::Version(ClientVersion::TooOld, named),
            "The agent did not move to the account “Work”: the installed version of Claude Code \
             does not tell how much of its limit is left. Update Claude Code to 2.1.318 or later, \
             and adehq will check this account by itself.",
            "Агент не перешёл на аккаунт «Work»: установленная версия Claude Code не сообщает, \
             сколько лимита на нём осталось. Обновите Claude Code до 2.1.318 или новее, и adehq \
             проверит этот аккаунт сам.",
        ),
        (
            NotMoved::Version(ClientVersion::Blocked, named),
            "The agent did not move to the account “Work”: with the installed version of Claude \
             Code adehq cannot tell how much of its limit is left. If you need it now, start the \
             agent yourself. Once the next version is installed, adehq will check this account by \
             itself.",
            "Агент не перешёл на аккаунт «Work»: с установленной версией Claude Code adehq не может \
             узнать, сколько лимита на нём осталось. Если нужно, запустите агента сами. После \
             установки следующей версии Claude Code adehq проверит этот аккаунт сам.",
        ),
    ] {
        assert_eq!(why.text(Language::English), english);
        assert_eq!(why.text(Language::Russian), russian);
    }
}
