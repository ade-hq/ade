pub(crate) mod import;
mod media;

use std::{collections::HashSet, path::PathBuf};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{Datelike, NaiveDate};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    ipc::{Caller, control::grants, error, internal, not_found, object, receipts::Receipt},
    store::{Change, Completion, OperationProgress, Store, StoreError, tasks::NewMail},
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        agents::AdapterAgentMode,
        common::{AuthScheme, Error, ErrorCode, Principal, PrincipalKind},
        control::ControlSet,
        events::SubscriptionData,
        owner_pages as wire,
        requests::Request,
        tasks::{TaskActor, TaskMailKind, TaskMailSource, TaskMailbox},
        terminals::Survivors,
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

pub(in crate::ipc) const PHONE_OPS: &[&str] = &[
    "proposal.list",
    "proposal.get",
    "proposal.media.read",
    "proposal.verdict",
    "decision.list",
];

pub(in crate::ipc) fn admit(
    store: &Store,
    caller: &Caller,
    principal: &Principal,
    op: &str,
    project: &str,
) -> Result<crate::store::ProjectRecord> {
    let refuse = |reason| grants::denied(caller.seat(), op, reason);
    match caller {
        Caller::Owner => {
            let desktop =
                principal.kind == PrincipalKind::Owner && principal.via == AuthScheme::Peer;
            let phone = principal.kind == PrincipalKind::Phone;
            if !(desktop && (PHONE_OPS.contains(&op) || op.starts_with("owner_pages.import_"))
                || phone && PHONE_OPS.contains(&op))
            {
                return Err(refuse("owner_only"));
            }
        }
        Caller::Role {
            role_id,
            terminal_id,
            generation,
            seat,
        } if principal.via == AuthScheme::RoleCapability => {
            if !(wire::WRITES.contains(&op)
                || matches!(op, "proposal.list" | "proposal.get" | "decision.list"))
            {
                return Err(refuse("owner_only"));
            }
            if principal.project_id.as_deref() != Some(project) {
                return Err(refuse("outside_scope"));
            }
            if !checked(store.live_generation(role_id))?.is_some_and(|(terminal, current)| {
                &terminal == terminal_id && current == *generation
            }) || !checked(store.role(role_id))?.is_some_and(|role| {
                role.removed_at.is_none()
                    && role.project_id == project
                    && role.control.is_some_and(|control| control.set == *seat)
            }) {
                return Err(crate::ipc::Fault::CapabilityRevoked.into_error());
            }
            if wire::WRITES.contains(&op)
                && !matches!(seat, ControlSet::Pm | ControlSet::Lead)
                && !(*seat == ControlSet::Agent
                    && checked(store.agent_mode(project))? == Some(AdapterAgentMode::Single))
            {
                return Err(refuse("not_in_set"));
            }
        }
        _ => return Err(refuse("owner_only")),
    }
    checked(store.project(project))?
        .filter(|p| p.removed_at.is_none())
        .ok_or_else(|| absent(caller, op, "project", project))
}

pub(super) fn dispatch(
    service: &Service,
    store: &mut Store,
    caller: &Caller,
    principal: &Principal,
    (op, project): (&str, &str),
    request: &Request,
    receipt: Option<Receipt>,
) -> Result<JsonObject> {
    let registered = admit(store, caller, principal, op, project)?;
    if let Some(replay) = receipt
        .as_ref()
        .map(|r| r.check(store))
        .transpose()?
        .flatten()
    {
        return Ok(replay);
    }
    let mut receipt = receipt;
    if let Some(receipt) = &mut receipt {
        receipt.request.scope.project_id = Some(project.into());
    }
    let entry = Entry {
        service,
        caller,
        principal,
        op,
        project,
    };
    let result = match request {
        Request::ProposalSubmit(call) => {
            entry.submit(store, &registered, required(&receipt)?, &call.args)
        }
        Request::ProposalList(call) => entry.proposals(store, &call.args),
        Request::ProposalGet(call) => entry.get(store, &call.args),
        Request::ProposalVerdict(call) => entry.verdict(store, required(&receipt)?, &call.args),
        Request::ProposalMediaRead(call) => entry.read_media(store, &call.args),
        Request::DecisionAdd(call) => entry.decide(store, required(&receipt)?, &call.args, false),
        Request::DecisionWithdraw(call) => entry.withdraw(store, required(&receipt)?, &call.args),
        Request::DecisionList(call) => entry.decisions(store, &call.args),
        Request::OwnerPagesImportPreview(call) => {
            import::preview(&entry, store, &registered, &call.args)
        }
        Request::OwnerPagesImportConfirm(call) => {
            import::confirm(&entry, store, &registered, required(&receipt)?, &call.args)
        }
        Request::OwnerPagesImportCancel(call) => {
            import::forget(&entry, &call.args);
            Ok(json!({}))
        }
        _ => Err(internal()),
    }?;
    Ok(object(result))
}

struct Entry<'a> {
    service: &'a Service,
    caller: &'a Caller,
    principal: &'a Principal,
    op: &'a str,
    project: &'a str,
}

impl Entry<'_> {
    fn missing(&self, kind: &str, id: &str) -> Error<ErrorCode> {
        absent(self.caller, self.op, kind, id)
    }

    fn role(&self, store: &Store) -> Result<Value> {
        let Caller::Role { role_id, .. } = self.caller else {
            return Err(internal());
        };
        let role = checked(store.role(role_id))?
            .filter(|r| r.project_id == self.project)
            .ok_or_else(|| grants::denied(self.caller.seat(), self.op, "outside_scope"))?;
        Ok(json!({"role_id":role.id,"label":role.title}))
    }

    fn proposal(&self, store: &Store, id: &str) -> Result<Value> {
        checked(store.owner_proposal(self.project, id))?.ok_or_else(|| self.missing("proposal", id))
    }

    fn decision(&self, store: &Store, id: &str) -> Result<Value> {
        checked(store.owner_decision(self.project, Some(id), None))?
            .ok_or_else(|| self.missing("decision", id))
    }

    fn submit(
        &self,
        store: &mut Store,
        project: &crate::store::ProjectRecord,
        receipt: &Receipt,
        args: &wire::Submit,
    ) -> Result<Value> {
        required_text(&args.description, "/args/description")?;
        validate_links(&args.links)?;
        let mut ids = HashSet::new();
        let mut actions = HashSet::new();
        for (index, option) in args.options.iter().enumerate() {
            required_text(&option.label, &format!("/args/options/{index}/label"))?;
            if !ids.insert(&option.id)
                || option
                    .action
                    .as_ref()
                    .is_some_and(|action| !actions.insert(action))
            {
                return Err(invalid(
                    "duplicate_option",
                    &format!("/args/options/{index}"),
                ));
            }
        }
        let at = timestamp(now());
        let role = self.role(store)?;
        let (mut proposal, next) = if let Some(id) = &args.proposal_id {
            let proposal = self.proposal(store, id)?;
            if proposal["asked_by"]["role_id"] != role["role_id"] {
                return Err(grants::denied(self.caller.seat(), self.op, "outside_scope"));
            }
            let number = round_number(&proposal["current_round"])?;
            if Some(number) != args.expected_round {
                return Err(conflict("stale_round"));
            }
            let revision = revision(&proposal["current_round"])?;
            if revision == 0 {
                return Err(conflict("round_open"));
            }
            if Some(revision) != args.expected_verdict_revision {
                return Err(conflict("stale_verdict"));
            }
            (proposal, increment(number)?)
        } else {
            let title = args.title.as_deref().ok_or_else(internal)?;
            required_text(title, "/args/title")?;
            (
                json!({"id":Uuid::now_v7(),"project_id":self.project,"title":title,
                    "area":args.area,"asked_by":role,"created_at":at}),
                1,
            )
        };
        let paths = self.service.platform.paths.as_ref();
        let mut roots: Vec<PathBuf> = Vec::new();
        if paths
            .file_id(project.canonical_path.as_path())
            .ok()
            .as_ref()
            == Some(&project.file_id)
        {
            roots.extend(project.canonical_path.as_path().canonicalize());
        }
        for worktree in checked(store.worktrees(self.project))? {
            if let (Some(path), Some(id)) = (&worktree.canonical_path, &worktree.file_id)
                && paths.file_id(path.as_path()).ok().as_ref() == Some(id)
            {
                roots.extend(path.as_path().canonicalize());
            }
        }
        let mut remaining = media::ROUND_LIMIT;
        let mut files = Vec::new();
        for (index, item) in args.media.iter().enumerate() {
            let staged = media::stage(paths, item, &roots, remaining, true)
                .map_err(|_| invalid("invalid_media", &format!("/args/media/{index}")))?;
            remaining -= staged.metadata["size_bytes"]
                .as_u64()
                .ok_or_else(internal)?;
            files.push(staged);
        }
        proposal["current_round"] = json!({"number":next,"submitted_at":at,"description":args.description,
            "options":args.options,"links":args.links,"verdict":null,
            "media":files.iter().map(|file|&file.metadata).collect::<Vec<_>>()});
        proposal["state"] = json!("open");
        let result = json!({"proposal":proposal});
        proposal["expected_verdict_revision"] = json!(args.expected_verdict_revision);
        let (reply, committed) = self.commit(
            store,
            receipt,
            &[Change::OwnerRound(&proposal)],
            result,
            "proposals",
        )?;
        if committed {
            files.iter_mut().for_each(media::Staged::keep);
        }
        Ok(reply)
    }

    fn proposals(&self, store: &Store, args: &wire::ProposalList) -> Result<Value> {
        let filter = json!([self.project, "proposals", args.state]);
        let after = cursor(&filter, args.cursor.as_deref())?;
        let limit = args.limit.unwrap_or(10);
        let (ids, next) = page(
            checked(store.owner_proposal_ids(
                self.project,
                args.state.as_deref(),
                after.as_deref(),
                limit + 1,
            ))?,
            limit,
            &filter,
            |id| id.clone(),
        );
        let proposals = ids
            .iter()
            .map(|id| self.proposal(store, id))
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"proposals":proposals,"next_cursor":next}))
    }

    fn get(&self, store: &Store, args: &wire::ProposalGet) -> Result<Value> {
        let proposal = self.proposal(store, &args.proposal_id)?;
        let current = round_number(&proposal["current_round"])?;
        let number = args.round.unwrap_or(current);
        let round = checked(store.owner_round(&args.proposal_id, number))?
            .ok_or_else(|| self.missing("round", &args.proposal_id))?;
        let filter = json!([self.project, "verdicts", args.proposal_id, number]);
        let after = cursor(&filter, args.verdict_cursor.as_deref())?
            .map(|s| s.parse::<u32>())
            .transpose()
            .map_err(|_| invalid("invalid_cursor", "/args/verdict_cursor"))?;
        let (history, next) = page(
            checked(store.owner_verdicts(&args.proposal_id, number, after, 11))?,
            10,
            &filter,
            |v| v["revision"].to_string(),
        );
        Ok(
            json!({"proposal":proposal,"round":round,"verdict_history":history,"next_verdict_cursor":next}),
        )
    }

    fn verdict(&self, store: &mut Store, receipt: &Receipt, args: &wire::Verdict) -> Result<Value> {
        let mut proposal = self.proposal(store, &args.proposal_id)?;
        let round = &mut proposal["current_round"];
        if round_number(round)? != args.round {
            return Err(conflict("stale_round"));
        }
        let previous = revision(round)?;
        if previous != args.expected_verdict_revision {
            return Err(conflict("stale_verdict"));
        }
        let option = round["options"]
            .as_array()
            .and_then(|options| options.iter().find(|o| o["id"] == args.option_id))
            .ok_or_else(|| invalid("unknown_option", "/args/option_id"))?;
        if option["action"] == "rework" {
            required_text(&args.words, "/args/words")?;
        }
        let revision = increment(previous)?;
        let at = now();
        let (actor, source) = if self.principal.kind == PrincipalKind::Phone {
            (
                json!({"kind":"owner","surface":"phone","device_id":self.principal.device_id}),
                TaskMailSource::Phone,
            )
        } else {
            (
                json!({"kind":"owner","surface":"desktop"}),
                TaskMailSource::Computer,
            )
        };
        let verdict = json!({"revision":revision,"option_id":args.option_id,"words":args.words,
                             "at":timestamp(at),"by":actor});
        round["verdict"] = verdict.clone();
        proposal["state"] = json!("answered");
        let mut mail = None;
        if let Some(role_id) = proposal["asked_by"]["role_id"].as_str()
            && checked(store.role(role_id))?
                .is_some_and(|role| role.project_id == self.project && role.removed_at.is_none())
        {
            mail = Some(NewMail {
                id: Uuid::now_v7().to_string(),
                project_id: self.project.into(),
                task_id: None,
                from: TaskActor::Owner,
                owner_source: Some(source),
                to: TaskMailbox::Role {
                    role_id: role_id.into(),
                },
                kind: TaskMailKind::Note,
                text: format!(
                    "Proposal {} round {} verdict revision {}: {}. Read: ade proposal get {} --round {}",
                    args.proposal_id,
                    args.round,
                    revision,
                    args.option_id,
                    args.proposal_id,
                    args.round
                ),
                reply_to: None,
                sent_at: at,
            });
        }
        let changes = [Change::OwnerVerdict(
            &args.proposal_id,
            args.round,
            &verdict,
            mail.as_ref(),
        )];
        let (reply, committed) = self.commit(
            store,
            receipt,
            &changes,
            json!({"proposal":proposal}),
            "proposals",
        )?;
        if committed && mail.is_some() {
            crate::tasks::mail::flush(self.service, store);
        }
        Ok(reply)
    }

    fn read_media(&self, store: &Store, args: &wire::MediaRead) -> Result<Value> {
        self.proposal(store, &args.proposal_id)?;
        let round = checked(store.owner_round(&args.proposal_id, args.round))?;
        let size = round
            .as_ref()
            .and_then(|r| r["media"].as_array())
            .and_then(|items| items.iter().find(|item| item["id"] == args.media_id))
            .and_then(|item| item["size_bytes"].as_u64())
            .ok_or_else(|| self.missing("proposal media", &args.media_id))?;
        if args.offset > size {
            return Err(invalid("invalid_offset", "/args/offset"));
        }
        media::read(
            self.service.platform.paths.as_ref(),
            &args.media_id,
            size,
            args.offset,
        )
        .map_err(|_| internal())
    }

    fn decide(
        &self,
        store: &mut Store,
        receipt: &Receipt,
        args: &wire::DecisionAdd,
        withdrawn: bool,
    ) -> Result<Value> {
        required_text(&args.title, "/args/title")?;
        required_text(&args.words, "/args/words")?;
        date(&args.date).ok_or_else(|| invalid("invalid_date", "/args/date"))?;
        validate_links(&args.links)?;
        if let Some(id) = &args.replaces {
            let head = self.decision(store, id)?;
            if !head["replaced_by"].is_null() {
                return Err(conflict("decision_not_head"));
            }
            if withdrawn && head["withdrawn"] == true {
                return Err(conflict("decision_withdrawn"));
            }
        }
        let decision = json!({"id":Uuid::now_v7(),"project_id":self.project,"topics":args.topics,
            "title":args.title,"words":args.words,"date":args.date,"links":args.links,
            "recorded_by":self.role(store)?,"created_at":timestamp(now()),"source_reference":null,
            "legacy_id":null,"replaces":args.replaces,"replaced_by":null,"withdrawn":withdrawn,"current":!withdrawn});
        self.commit(
            store,
            receipt,
            &[Change::OwnerDecision(&decision)],
            json!({"decision":decision}),
            "decisions",
        )
        .map(|(reply, _)| reply)
    }

    fn withdraw(
        &self,
        store: &mut Store,
        receipt: &Receipt,
        args: &wire::DecisionWithdraw,
    ) -> Result<Value> {
        let head = self.decision(store, &args.decision_id)?;
        self.decide(
            store,
            receipt,
            &wire::DecisionAdd {
                project_id: args.project_id.clone(),
                topics: serde_json::from_value(head["topics"].clone()).map_err(|_| internal())?,
                title: head["title"].as_str().ok_or_else(internal)?.into(),
                words: args.words.clone(),
                date: args.date.clone(),
                links: args.links.clone(),
                replaces: Some(args.decision_id.clone()),
            },
            true,
        )
    }

    fn decisions(&self, store: &Store, args: &wire::DecisionList) -> Result<Value> {
        let limit = args.limit.unwrap_or(10);
        let head = if let Some(history) = &args.history_of {
            Some(
                checked(store.owner_decision(
                    self.project,
                    history.decision_id.as_deref(),
                    history.legacy_id.as_deref(),
                ))?
                .ok_or_else(|| {
                    self.missing(
                        "decision",
                        history
                            .decision_id
                            .as_deref()
                            .or(history.legacy_id.as_deref())
                            .unwrap_or_default(),
                    )
                })?,
            )
        } else {
            None
        };
        let filter = json!([
            self.project,
            "decisions",
            args.topic,
            args.view,
            head.as_ref().map(|h| &h["id"])
        ]);
        let after = cursor(&filter, args.cursor.as_deref())?;
        let records = if let Some(decision) = head {
            checked(store.owner_chain(
                self.project,
                decision["id"].as_str().ok_or_else(internal)?,
                after.as_deref(),
                limit + 1,
            ))?
        } else {
            checked(store.owner_decisions(
                self.project,
                args.topic.as_deref(),
                args.view.as_deref() == Some("withdrawn"),
                after.as_deref(),
                limit + 1,
            ))?
        };
        let (decisions, next) = page(records, limit, &filter, |value| {
            value["id"].as_str().unwrap_or_default().to_owned()
        });
        Ok(json!({"decisions":decisions,"next_cursor":next}))
    }

    fn commit(
        &self,
        store: &mut Store,
        receipt: &Receipt,
        changes: &[Change<'_>],
        result: Value,
        section: &str,
    ) -> Result<(Value, bool)> {
        let progress = OperationProgress {
            phase: None,
            plan: None,
            trees: Vec::new(),
            unit_kind: None,
            survivors: Survivors::None,
        };
        if let Some(replay) = receipt.admit_completed(
            store,
            &progress,
            changes,
            &Completion::Succeeded(object(result.clone())),
        )? {
            return Ok((json!(replay), false));
        }
        self.service.hub.publish(
            SubscriptionData::OwnerPagesChanged {
                project_id: self.project.into(),
                section: section.into(),
            },
            None,
        );
        Ok((result, true))
    }
}

fn absent(caller: &Caller, op: &str, kind: &str, id: &str) -> Error<ErrorCode> {
    if matches!(caller, Caller::Owner) {
        not_found(kind, id)
    } else {
        grants::denied(caller.seat(), op, "outside_scope")
    }
}

fn checked<T>(value: std::result::Result<T, StoreError>) -> Result<T> {
    value.map_err(|_| internal())
}

fn required(receipt: &Option<Receipt>) -> Result<&Receipt> {
    receipt.as_ref().ok_or_else(internal)
}

fn conflict(reason: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Owner page data has changed",
        false,
        json!({"reason":reason}),
    )
}

fn invalid(reason: &str, pointer: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Invalid owner page argument",
        false,
        json!({"reason":reason,"pointer":pointer}),
    )
}

fn required_text(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(invalid("required_field", field))
    } else {
        Ok(())
    }
}

fn date(value: &str) -> Option<NaiveDate> {
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    (date.year() > 0 && date.format("%Y-%m-%d").to_string() == value).then_some(date)
}

fn valid_url(value: &str) -> bool {
    if !value.starts_with("https://") && !value.starts_with("http://")
        || value.chars().any(char::is_whitespace)
    {
        return false;
    }
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
    !authority.is_some_and(|s| s.contains('@') || s.contains('\\'))
        && url::Url::parse(value).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        })
}

fn validate_links(links: &[wire::Link]) -> Result<()> {
    for (index, link) in links.iter().enumerate() {
        required_text(&link.label, &format!("/args/links/{index}/label"))?;
        if !valid_url(&link.url) {
            return Err(invalid("invalid_link", &format!("/args/links/{index}/url")));
        }
    }
    Ok(())
}

fn round_number(round: &Value) -> Result<u32> {
    round["number"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(internal)
}

fn revision(round: &Value) -> Result<u32> {
    u32::try_from(round["verdict"]["revision"].as_u64().unwrap_or_default()).map_err(|_| internal())
}

fn increment(value: u32) -> Result<u32> {
    value
        .checked_add(1)
        .ok_or_else(|| conflict("sequence_exhausted"))
}

fn filter_hash(filter: &Value) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(filter.to_string()))
}

fn cursor(filter: &Value, value: Option<&str>) -> Result<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    let parse = || {
        let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
        let (tag, key): (String, String) = serde_json::from_slice(&bytes).ok()?;
        (tag == filter_hash(filter)).then_some(key)
    };
    parse()
        .map(Some)
        .ok_or_else(|| invalid("invalid_cursor", "/args/cursor"))
}

fn page<T>(
    mut values: Vec<T>,
    limit: usize,
    filter: &Value,
    key: impl Fn(&T) -> String,
) -> (Vec<T>, Option<String>) {
    let more = values.len() > limit;
    values.truncate(limit);
    let next = values
        .last()
        .filter(|_| more)
        .map(|last| URL_SAFE_NO_PAD.encode(json!([filter_hash(filter), key(last)]).to_string()));
    (values, next)
}
