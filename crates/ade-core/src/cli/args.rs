use std::{collections::BTreeMap, ffi::OsString, time::Duration};

use tokio::time::Instant;
use uuid::{Uuid, Version};

use crate::wire::control::ControlSessionSet;

use super::{
    Failure, events, mail, merge, owner_pages, pick, reviews, roles, settings, sprints, strictness,
    tasks, terminals::Wait, worktrees,
};

pub(super) const HELP: &str = "\
Usage: ade [--json] [--session NAME] [--project KEY] COMMAND
  context
  proposal submit --file FILE | list | get ID [--round N]
  decision add --file FILE | list | withdraw ID --file FILE
  project list | ci
  pick policy get | replace FILE DIGEST ENGINE
  pick hold list | set ACCOUNT UNTIL WHY [CONFIRM_IMPACT] | lift ACCOUNT HOLD
  pick exception record START_OP CLIENT MODEL EFFORT|- SAID_AT OWNER_WORDS
  pick history [--task ID] [--role ID] [--after SEQ] [--limit N]
  project run show | clear | set --label TEXT --command COMMAND [--cwd main|worktree]
  role list | show ROLE
  role start ROLE --as lead [--task KEY --for lead]
    Ask the owner to make an idle or stopped worker the lead and resume its conversation.
  role start KEY [--as SET] [--title TEXT] (--worktree WORKTREE | --main)
    [--client CLIENT] [--account LABEL_OR_ID] [--model MODEL] [--effort EFFORT] [--sandbox off|worktree]
    [--dialogue] [--brief FILE]
    [--task KEY --for work|review [--continues ROLE --cause CAUSE] [--same-maker WHY] [--review-part ID [--review-plan FILE]]]
    For a review, use --task KEY --for review. The reviewer set is automatic.
    The project's account plan gives the client, the account and the model. Add --client in a
    project without a plan, when a person named the client, and always beside --account or --model:
    the role then starts on it or is refused. Without --client an agent's start stays on the client
    that a person chose for the role.
    --model and --effort count in a project with an account plan too: the plan picks the account
    for them, or the start is refused with the reason.
    --dialogue opens the role in Write in Dialogue: a team message wakes it while it runs and
    is idle. Claude Code only, for a PM or lead. Idle compaction works only in an ordinary
    terminal.
  role relaunch ROLE (--resume | --new) [--account LABEL_OR_ID] [--model MODEL]
    [--effort EFFORT] [--sandbox off|worktree] [--brief FILE] [--wait-rest SECONDS]
  role stop ROLE [--generation N] | remove ROLE | keep ROLE [--until TIME | --off]
  role set-sandbox ROLE off|worktree
  role reap [ROLE...] [--dry-run] [--remove-worktree]
  terminal list | read TAB [--lines N]
  terminal wait TAB... [--until CONDITION[,CONDITION...]] [--after TIME] [--timeout SECONDS]
  dialogue ROLE [--limit N]
  worktree list
  worktree create KEY [--branch NAME | --existing-branch NAME] [--base REF]
    Uses the lowercase key as the folder name and adds a number if it is taken.
    With --op-id, it tries only the original name.
  worktree remove WORKTREE [--delete-branch] [--accept-ignored DIGEST] [--external]
  worktree cleanup [--remove WORKTREE...] | log [--limit N]
    Cleanup lists the task folders that can go and why the others stay. It removes only the
    folders that --remove names; --op-id takes exactly one of them. Log shows the last 30 days.
  task brief render --file FILE | task brief lint --file FILE
    Offline, without global options. Use - for stdin. Lint is silent on success.
    Supply one UTF-8 JSON object (up to 2 MiB). The rendered brief must fit in 64 KiB.
    Strings: task, kind (implementation|critical|design|research|routine), purpose
      (work|review), branch, base, destination, base_rules, area_rules, request, scope, acceptance.
    Booleans: read_only, commit. Research and review require read_only=true.
    Set commit=false for read-only work. For review only, include report_id and
    report_sha256 (64 hex digits). The destination is printed, never written.
  task list [--mine] [--closed] | show [KEY] | events [KEY] | report ID
    Board filters: [--board-status STATUS] [--assignee person:UUID|role:UUID]
      [--label LABEL] [--sprint UUID] [--active|--archived]
  task create --title TITLE --kind KIND [--body FILE] [--words TEXT --said-at TIME --source SOURCE]
    [--parent KEY] [--stacked-on KEY] [--key KEY] [--target BRANCH]
  task update [KEY] [--title TITLE] [--kind KIND] [--body FILE] [--head COMMIT]
    [--words TEXT --said-at TIME --source SOURCE] [--worktree WORKTREE]
    [--parent KEY|none] [--stacked-on KEY|none] [--max-rounds N] [--target BRANCH|none]
    --target is the branch the work is merged into. Without it: that of the parent task, else
    the project's.
  task comment KEY --body FILE | archive KEY
    Board fields for create/update: [--board-status STATUS] [--position N]
      [--assignees LIST|none] [--labels JSON_ARRAY] [--sprint UUID|none]
  strictness get | set STEP (--branch BRANCH | --task KEY) --why WORDS
    How strictly agents work, for the project, its branches and its tasks. A PM proposes the step
    that the person named for a branch or an open task, with their words, and the person confirms
    it. STEP is draft, fast, usual, careful, maximum, or none to take that step away.
  sprint list [--before UUID] [--limit N] | show UUID
  sprint create --name NAME --start YYYY-MM-DD --end YYYY-MM-DD [--goal TEXT]
  sprint update UUID [--name NAME] [--start YYYY-MM-DD] [--end YYYY-MM-DD] [--goal TEXT|--clear-goal]
  sprint start UUID
  sprint preview UUID --to UUID|backlog
  sprint complete UUID --to UUID|backlog --preview TOKEN
  task dispatch [KEY] --to ROLE|session:NAME --for lead|work|review [--note TEXT]
    [--continues ROLE --cause limit|exited|replaced] [--same-maker WHY] [--review-part ID [--review-plan FILE]]
  task return [KEY] --ready|--blocked|--declined --summary TEXT [--head COMMIT] [--report FILE]
    --ready also takes --all-done, or --not-done \"WHAT: WHY\" for each thing left out
  task reassign --from ROLE|session:NAME --to ROLE|session:NAME [KEY...]
  task recall [KEY] --why WHY | reopen [KEY] --why WHY [--regression]
  task close [KEY] --as OUTCOME [--by KEY] [--note TEXT] [--withdraw]
    [--gate RESULT] [--first-gate RESULT] [--reviews N] [--verdict VERDICT]
    [--serious N] [--dropped N] [--rollback N] [--commit ID]...
  mail send [--to ROLE|session:NAME|owner] [--task KEY] [--question]
    [--reply ID [--no-answer]] [--wait SECONDS] --text-file FILE
  mail inbox | ack ID...
  event wait [--task KEY]... [--ci COMMIT [--handin] [--newer-than RECEIPT]
    [--attempt RUN/N]] [--no-mail] [--timeout SECONDS]
  review submit [KEY] --approve|--changes (--head COMMIT | --of-report ID)
    --findings FILE --report FILE
  review resolve [KEY] FINDING --fixed COMMIT|--fixed-in-report ID|--backlog KEY|--dropped WHY
  review verify-fix [KEY] --review ID (--head COMMIT | --of-report ID)
    --cause findings|ci|conflict [--ci-receipt ID] [--why-bounded WHY] --report FILE
  review allow-same-maker [KEY] --review ID --why WHY
  merge check KEY... | approve KEY... --head COMMIT | record KEY... --commit COMMIT
  Receipt-backed writes take [--op-id OP_ID]. Approval waits take [--timeout SECONDS].
  While adehq is starting, a command that writes tries again for up to 30 seconds, and so does
  every command with --session. Without one, settings, mail ack, review resolve and commands that
  only read end at once: run them again.
  settings list | get ID | explain ID | set ID VALUE | reset ID
  limits | spend | models
  operation OP_ID
  session open NAME --project KEY --set pm|lead|duty [--timeout SECONDS]
  --help | --version";

pub(super) struct OfflineBrief<'a> {
    pub file: &'a str,
    pub render: bool,
}

// Parse this local command before global options can consume the file name.
pub(super) fn offline_brief(raw: &[OsString]) -> Result<Option<OfflineBrief<'_>>, Failure> {
    let [group, command, rest @ ..] = raw else {
        return Ok(None);
    };
    if group != "task" || command != "brief" {
        return Ok(None);
    }
    let [action, flag, file] = rest else {
        return Err(Failure::usage(
            "Expected task brief render|lint --file FILE",
        ));
    };
    let render = match action.to_str() {
        Some("render") => true,
        Some("lint") => false,
        _ => return Err(Failure::usage("Expected task brief render or lint")),
    };
    let file = file
        .to_str()
        .filter(|path| flag == "--file" && !path.is_empty())
        .ok_or_else(|| Failure::usage("Expected --file followed by a UTF-8 path or -"))?;
    Ok(Some(OfflineBrief { file, render }))
}

pub(super) struct Args {
    pub json: bool,
    pub session: Option<String>,
    pub project: Option<String>,
    pub command: Command,
    pub op_id: Option<Uuid>,
    pub approval_timeout: Duration,
}

pub(super) enum Command {
    Help,
    Version,
    Context,
    ProjectList,
    ProjectCi,
    ProjectRunShow,
    ProjectRunClear,
    ProjectRunSet {
        label: String,
        command: String,
        worktree: bool,
    },
    RoleList,
    RoleShow(String),
    RoleWrite(roles::Write),
    TerminalList,
    TerminalRead(String, Option<u16>),
    TerminalWait(Wait),
    Dialogue(String, Option<u16>),
    WorktreeList,
    WorktreeWrite(worktrees::Write),
    Tasks(tasks::Command),
    Sprints(sprints::Command),
    Mail(mail::Command),
    Events(events::Wait),
    Reviews(reviews::Command),
    Merge(merge::Command),
    Limits,
    Spend,
    Models,
    Settings(settings::Command),
    Strictness(strictness::Command),
    Pick(pick::Command),
    OwnerPages(owner_pages::Command),
    Operation(Uuid),
    SessionOpen(String, ControlSessionSet),
}

impl Command {
    pub fn needs_project(&self) -> bool {
        if let Self::Pick(command) = self {
            return command.needs_project();
        }
        matches!(
            self,
            Self::ProjectCi
                | Self::ProjectRunShow
                | Self::ProjectRunClear
                | Self::ProjectRunSet { .. }
                | Self::RoleList
                | Self::RoleShow(_)
                | Self::RoleWrite(_)
                | Self::TerminalList
                | Self::TerminalRead(..)
                | Self::TerminalWait(_)
                | Self::Dialogue(..)
                | Self::WorktreeList
                | Self::WorktreeWrite(_)
                | Self::SessionOpen(..)
                | Self::OwnerPages(_)
                | Self::Tasks(_)
                | Self::Sprints(_)
                | Self::Mail(_)
                | Self::Events(_)
                | Self::Reviews(_)
                | Self::Merge(_)
                | Self::Strictness(_)
        )
    }

    /// Whether one `--op-id` names what the command does.
    pub fn receipt(&self) -> bool {
        match self {
            Self::Pick(command) => command.receipt(),
            Self::OwnerPages(command) => command.receipt(),
            Self::Tasks(command) => command.receipt(),
            Self::Sprints(command) => command.receipt(),
            Self::Mail(command) => command.receipt(),
            Self::Reviews(command) => command.receipt(),
            Self::Merge(command) => command.receipt(),
            Self::Strictness(command) => command.receipt(),
            Self::WorktreeWrite(command) => command.receipt(),
            Self::RoleWrite(command) => matches!(
                command,
                roles::Write::Start { .. }
                    | roles::Write::Relaunch { .. }
                    | roles::Write::Stop { .. }
                    | roles::Write::Remove(_)
            ),
            _ => false,
        }
    }

    /// Whether what the command reads first belongs to a write and waits for the core with it.
    /// `settings`, `mail ack` and `review resolve` are left out: the core refuses them to a caller
    /// without a session, and a session has waited in its hello.
    pub fn reads_for_a_write(&self) -> bool {
        match self {
            Self::SessionOpen(..) | Self::ProjectRunClear | Self::ProjectRunSet { .. } => true,
            Self::RoleWrite(command) => {
                !matches!(command, roles::Write::Reap { dry_run: true, .. })
            }
            Self::WorktreeWrite(worktrees::Write::Cleanup { remove }) => !remove.is_empty(),
            _ => self.receipt(),
        }
    }
}

impl Args {
    pub fn parse(raw: Vec<OsString>, json: bool) -> Result<Self, Failure> {
        let mut args = raw
            .into_iter()
            .map(|arg| {
                arg.into_string()
                    .map_err(|_| Failure::usage("Arguments must be UTF-8"))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter();
        let (mut session, mut project, mut lines, mut limit) = (None, None, None, None);
        let (mut until, mut after, mut timeout, mut set) = (None, None, None, None);
        let mut op_id = None;
        let mut words = Vec::new();
        let mut saw_json = false;
        while let Some(word) = args.next() {
            if matches!(word.as_str(), "--label" | "--command" | "--cwd")
                && words
                    .iter()
                    .map(String::as_str)
                    .take(3)
                    .eq(["project", "run", "set"])
            {
                words.push(word);
                words.push(
                    args.next()
                        .ok_or_else(|| Failure::usage("A run option needs a value"))?,
                );
                continue;
            }
            let slot = match word.as_str() {
                "--json" if !saw_json => {
                    saw_json = true;
                    continue;
                }
                "--session" => &mut session,
                "--project" => &mut project,
                "--lines" => &mut lines,
                "--limit" => &mut limit,
                "--until" => &mut until,
                "--after" => &mut after,
                "--timeout" => &mut timeout,
                "--set" => &mut set,
                "--op-id" => &mut op_id,
                _ => {
                    words.push(word);
                    continue;
                }
            };
            if slot.is_some() {
                return Err(Failure::usage(format!("{word} can only be given once")));
            }
            *slot = Some(
                args.next()
                    .filter(|value| key(value))
                    .ok_or_else(|| Failure::usage(format!("{word} needs a value")))?,
            );
        }

        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let command = match words.as_slice() {
            [] | ["--help" | "-h"] | ["sprint", "--help" | "-h"] => Command::Help,
            ["--version"] => Command::Version,
            ["context"] => Command::Context,
            ["project", "list"] => Command::ProjectList,
            ["project", "ci"] => Command::ProjectCi,
            ["project", "run", "show"] => Command::ProjectRunShow,
            ["project", "run", "clear"] => Command::ProjectRunClear,
            ["project", "run", "set", options @ ..] => project_run(options)?,
            ["role", "list"] => Command::RoleList,
            ["role", "show", role] if key(role) => Command::RoleShow((*role).into()),
            [
                "role",
                action @ ("start" | "relaunch" | "stop" | "remove" | "keep" | "reap"
                | "set-sandbox"),
                rest @ ..,
            ] => Command::RoleWrite(roles::Write::parse(action, rest, &mut until)?),
            ["terminal", "list"] => Command::TerminalList,
            ["terminal", "read", tab] if key(tab) => {
                Command::TerminalRead((*tab).into(), count(lines.take(), "--lines", 2000)?)
            }
            ["terminal", "wait", tabs @ ..] if tabs.iter().copied().all(key) => {
                Command::TerminalWait(Wait::parse(
                    tabs,
                    until.take(),
                    after.take(),
                    timeout.take(),
                )?)
            }
            ["dialogue", role] if key(role) => {
                Command::Dialogue((*role).into(), count(limit.take(), "--limit", 200)?)
            }
            ["worktree", "list"] => Command::WorktreeList,
            ["worktree", "log"] => Command::WorktreeWrite(worktrees::Write::Log {
                limit: count(limit.take(), "--limit", 100)?,
            }),
            [
                "worktree",
                action @ ("create" | "remove" | "cleanup"),
                rest @ ..,
            ] => Command::WorktreeWrite(worktrees::Write::parse(action, rest)?),
            ["pick", rest @ ..] => {
                Command::Pick(pick::Command::parse(rest, &mut after, &mut limit)?)
            }
            [family @ ("proposal" | "decision"), action, rest @ ..] => Command::OwnerPages(
                owner_pages::Command::parse(family, action, rest, &mut limit)?,
            ),
            ["settings", rest @ ..] => Command::Settings(settings::Command::parse(rest)?),
            ["strictness", rest @ ..] => Command::Strictness(strictness::Command::parse(rest)?),
            ["task", action, rest @ ..] => Command::Tasks(tasks::Command::parse(action, rest)?),
            ["sprint", action, rest @ ..] => Command::Sprints(sprints::Command::parse(
                action,
                rest,
                if *action == "list" {
                    count(limit.take(), "--limit", 100)?
                } else {
                    None
                },
            )?),
            ["mail", action, rest @ ..] => Command::Mail(mail::Command::parse(action, rest)?),
            ["event", "wait", rest @ ..] => {
                Command::Events(events::Wait::parse(rest, timeout.take())?)
            }
            ["review", action, rest @ ..] => {
                Command::Reviews(reviews::Command::parse(action, rest)?)
            }
            ["merge", action, rest @ ..] => Command::Merge(merge::Command::parse(action, rest)?),
            ["limits"] => Command::Limits,
            ["spend"] => Command::Spend,
            ["models"] => Command::Models,
            ["session", "open", name] => {
                ade_platform::portable::names::check_slug(name)
                    .map_err(|_| Failure::usage("Session name must be a valid slug"))?;
                if project.is_none() || session.is_some() {
                    return Err(Failure::usage(
                        "Session open requires --project and cannot take --session",
                    ));
                }
                let set = match set.take().as_deref() {
                    Some("pm") => ControlSessionSet::Pm,
                    Some("lead") => ControlSessionSet::Lead,
                    Some("duty") => ControlSessionSet::Duty,
                    _ => {
                        return Err(Failure::usage(
                            "Session open requires --set pm, lead or duty",
                        ));
                    }
                };
                Command::SessionOpen((*name).into(), set)
            }
            ["operation", id] => Command::Operation(operation_id(id)?),
            _ => return Err(Failure::usage("Unknown command or flag")),
        };
        if lines.is_some() || limit.is_some() {
            return Err(Failure::usage(
                "--lines is for terminal read. --limit is for dialogue, sprint list or worktree log.",
            ));
        }
        if until.is_some() || after.is_some() || set.is_some() {
            return Err(Failure::usage(
                "--until and --after are for terminal wait, and --set is for session open",
            ));
        }
        if op_id.is_some() && !command.receipt() {
            return Err(Failure::usage(
                "--op-id needs a receipt-backed writing command",
            ));
        }
        let op_id = op_id.as_deref().map(operation_id).transpose()?;
        let approval_timeout = timeout_duration(timeout.as_deref())?;
        if let Some(name) = &session {
            ade_platform::portable::names::check_slug(name)
                .map_err(|_| Failure::usage("--session needs a valid slug"))?;
        }
        Ok(Self {
            json,
            session,
            project,
            command,
            op_id,
            approval_timeout,
        })
    }
}

fn key(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-')
}

fn count(value: Option<String>, flag: &str, max: u16) -> Result<Option<u16>, Failure> {
    value
        .map(|value| {
            value
                .parse()
                .ok()
                .filter(|count| (1..=max).contains(count))
                .ok_or_else(|| Failure::usage(format!("{flag} must be between 1 and {max}")))
        })
        .transpose()
}

pub(super) fn timeout_duration(value: Option<&str>) -> Result<Duration, Failure> {
    let seconds = value
        .unwrap_or("540")
        .parse()
        .map_err(|_| Failure::usage("--timeout needs a whole number of seconds"))?;
    let timeout = Duration::from_secs(seconds);
    Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| Failure::usage("--timeout is too large"))?;
    Ok(timeout)
}

fn operation_id(value: &str) -> Result<Uuid, Failure> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| id.get_version() == Some(Version::SortRand))
        .ok_or_else(|| Failure::usage("OP_ID must be a UUIDv7"))
}

pub(super) struct Options<'a> {
    pub names: Vec<&'a str>,
    pub repeated: Vec<&'a str>,
    values: BTreeMap<&'a str, &'a str>,
}

impl<'a> Options<'a> {
    pub fn parse(words: &[&'a str], values: &[&str], switches: &[&str]) -> Result<Self, Failure> {
        Self::parse_repeating(words, values, switches, None)
    }

    pub fn parse_repeating(
        words: &[&'a str],
        values: &[&str],
        switches: &[&str],
        repeated: Option<&str>,
    ) -> Result<Self, Failure> {
        let mut parsed = Self {
            names: Vec::new(),
            repeated: Vec::new(),
            values: BTreeMap::new(),
        };
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            let value = if Some(word) == repeated {
                parsed.repeated.push(
                    words
                        .next()
                        .filter(|value| key(value))
                        .ok_or_else(|| Failure::usage(format!("{word} needs a value")))?,
                );
                continue;
            } else if values.contains(&word) {
                words
                    .next()
                    .filter(|value| {
                        key(value)
                            || (matches!(
                                word,
                                "--brief" | "--body" | "--text-file" | "--report" | "--file"
                            ) && *value == "-")
                    })
                    .ok_or_else(|| Failure::usage(format!("{word} needs a value")))?
            } else if switches.contains(&word) {
                ""
            } else if key(word) {
                parsed.names.push(word);
                continue;
            } else {
                return Err(Failure::usage(format!("Unknown flag {word}")));
            };
            if parsed.values.insert(word, value).is_some() {
                return Err(Failure::usage(format!("{word} can only be given once")));
            }
        }
        Ok(parsed)
    }

    pub fn one_name(&self) -> Result<String, Failure> {
        match self.names.as_slice() {
            [name] => Ok((*name).to_owned()),
            _ => Err(Failure::usage("This command needs exactly one name")),
        }
    }

    pub fn value(&self, flag: &str) -> Option<&'a str> {
        self.values.get(flag).copied()
    }

    pub fn has(&self, flag: &str) -> bool {
        self.values.contains_key(flag)
    }

    pub fn require(&self, flag: &str) -> Result<&'a str, Failure> {
        self.value(flag)
            .ok_or_else(|| Failure::usage(format!("{flag} is required")))
    }

    pub fn one_of<'flag>(&self, flags: &[&'flag str]) -> Result<&'flag str, Failure> {
        let mut found = flags.iter().copied().filter(|flag| self.has(flag));
        match (found.next(), found.next()) {
            (Some(flag), None) => Ok(flag),
            _ => Err(Failure::usage(format!(
                "Use exactly one of {}",
                flags.join(", ")
            ))),
        }
    }

    pub fn at_most_one(&self) -> Result<Option<String>, Failure> {
        match self.names.as_slice() {
            [] => Ok(None),
            [name] => Ok(Some((*name).into())),
            _ => Err(Failure::usage("This command takes at most one task key")),
        }
    }
}

fn project_run(options: &[&str]) -> Result<Command, Failure> {
    let mut label = None;
    let mut command = None;
    let mut worktree = None;
    let (pairs, rest) = options.as_chunks::<2>();
    for pair in pairs {
        match pair {
            ["--label", value] if label.is_none() => label = Some((*value).into()),
            ["--command", value] if command.is_none() => command = Some((*value).into()),
            ["--cwd", value @ ("main" | "worktree")] if worktree.is_none() => {
                worktree = Some(*value == "worktree");
            }
            _ => {
                return Err(Failure::usage(
                    "Use --label TEXT --command COMMAND [--cwd main|worktree]",
                ));
            }
        }
    }
    if !rest.is_empty() {
        return Err(Failure::usage("A run option needs a value"));
    }
    Ok(Command::ProjectRunSet {
        label: label.ok_or_else(|| Failure::usage("Missing --label TEXT"))?,
        command: command.ok_or_else(|| Failure::usage("Missing --command COMMAND"))?,
        worktree: worktree.unwrap_or(false),
    })
}
