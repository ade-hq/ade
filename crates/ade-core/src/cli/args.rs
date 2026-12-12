use std::{ffi::OsString, time::Duration};

use tokio::time::Instant;
use uuid::{Uuid, Version};

use crate::wire::control::ControlSessionSet;

use super::{Failure, terminals::Wait};

pub(super) const HELP: &str = "\
Usage: ade [--json] [--session NAME] [--project KEY] COMMAND
  context
  project list | ci
  role list | show ROLE
  terminal list | read TAB [--lines N]
  terminal wait TAB... [--until CONDITION[,CONDITION...]] [--after TIME] [--timeout SECONDS]
  dialogue ROLE [--limit N]
  worktree list
  limits | spend | models
  operation OP_ID
  session open NAME --project KEY --set pm|lead|duty [--timeout SECONDS]
  --help | --version";

pub(super) struct Args {
    pub json: bool,
    pub session: Option<String>,
    pub project: Option<String>,
    pub command: Command,
    pub approval_timeout: Duration,
}

pub(super) enum Command {
    Help,
    Version,
    Context,
    ProjectList,
    ProjectCi,
    RoleList,
    RoleShow(String),
    TerminalList,
    TerminalRead(String, Option<u16>),
    TerminalWait(Wait),
    Dialogue(String, Option<u16>),
    WorktreeList,
    Limits,
    Spend,
    Models,
    Operation(Uuid),
    SessionOpen(String, ControlSessionSet),
}

impl Command {
    pub fn needs_project(&self) -> bool {
        matches!(
            self,
            Self::ProjectCi
                | Self::RoleList
                | Self::RoleShow(_)
                | Self::TerminalList
                | Self::TerminalRead(..)
                | Self::TerminalWait(_)
                | Self::Dialogue(..)
                | Self::WorktreeList
                | Self::SessionOpen(..)
        )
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
        let mut words = Vec::new();
        let mut saw_json = false;
        while let Some(word) = args.next() {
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
                    .filter(|value| !value.is_empty() && !value.starts_with('-'))
                    .ok_or_else(|| Failure::usage(format!("{word} needs a value")))?,
            );
        }

        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let command = match words.as_slice() {
            [] | ["--help" | "-h"] => Command::Help,
            ["--version"] => Command::Version,
            ["context"] => Command::Context,
            ["project", "list"] => Command::ProjectList,
            ["project", "ci"] => Command::ProjectCi,
            ["role", "list"] => Command::RoleList,
            ["role", "show", role] if key(role) => Command::RoleShow((*role).into()),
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
            ["operation", id] => Command::Operation(
                Uuid::parse_str(id)
                    .ok()
                    .filter(|id| id.get_version() == Some(Version::SortRand))
                    .ok_or_else(|| Failure::usage("OP_ID must be a UUIDv7"))?,
            ),
            _ => return Err(Failure::usage("Unknown command or flag")),
        };
        if lines.is_some() || limit.is_some() {
            return Err(Failure::usage(
                "--lines is for terminal read and --limit is for dialogue",
            ));
        }
        if until.is_some() || after.is_some() || set.is_some() {
            return Err(Failure::usage(
                "--until and --after are for terminal wait, and --set is for session open",
            ));
        }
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
