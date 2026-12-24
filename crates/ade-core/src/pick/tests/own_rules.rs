//! What the owner's file holds, and what it leaves to the release (pick.md, "Policy file").
use super::*;

/// The rules as a release before version 2 stored them.
fn stored_whole() -> Value {
    let mut whole = json!(*ActivePolicy::release());
    whole["owner"] = json!({"allow_fable": false, "effort_ceiling": "xhigh",
        "fable_effort_ceiling": "high", "effort_by_client": {}});
    whole["kinds"] = version_1_tables();
    whole
}

fn version_1_tables() -> Value {
    serde_json::from_str(include_str!("../version-1-tables.json")).unwrap()
}

/// A later release: other models for three kinds of work, and looser limits.
fn later() -> Policy {
    let mut release = (*ActivePolicy::release()).clone();
    let opus = release.kinds[&Kind::Implementation]
        .iter()
        .find(|option| option.model == OPUS)
        .unwrap()
        .clone();
    for kind in [Kind::Implementation, Kind::Review, Kind::Research] {
        release.kinds.insert(kind, vec![opus.clone()]);
    }
    release.owner.allow_fable = true;
    release.owner.effort_ceiling = Effort::Max;
    release
}

fn over(release: &Policy, document: &Value) -> ActivePolicy {
    ActivePolicy::over(release, document.to_string().as_bytes()).unwrap()
}

/// What the form does: the whole rules in force go back with an edit.
fn saved(current: &ActivePolicy, edit: impl FnOnce(&mut Value)) -> ActivePolicy {
    let mut sent = json!(**current);
    edit(&mut sent);
    ActivePolicy::replacement(&sent, Some(current)).unwrap()
}

/// The event of ADE-566: the owner paused one project, a new release brought new models, and
/// their agents went on with the old ones for good.
#[test]
fn one_saved_pause_leaves_the_tables_to_the_release() {
    let saved = saved(&ActivePolicy::release(), |sent| {
        sent["projects"][TASK]["paused"] = json!(true);
    });
    let file = saved.document();
    assert_eq!(
        file,
        json!({"version": 2, "projects": {TASK: {"paused": true}}})
    );

    let setup = Setup::new(Kind::Implementation);
    let goes = |policy: &ActivePolicy| outcome(&evaluate(policy, &setup.request, &setup.snapshot));
    assert_eq!(goes(&saved), SOL_1);
    let read = over(&later(), &file);
    assert_eq!(goes(&read), "claude-opus-5-5 claude-1");
    assert!(read.projects[TASK].paused);
}

#[test]
fn a_changed_row_keeps_its_table_and_no_other() {
    let saved = saved(&ActivePolicy::release(), |sent| {
        sent["kinds"]["review"][0]["effort"] = json!("medium");
    });
    let file = saved.document();
    let own: Vec<_> = file["kinds"].as_object().unwrap().keys().collect();
    assert_eq!(own, ["review"]);
    let later = later();
    let read = over(&later, &file);
    for (kind, options) in &read.kinds {
        let from = if *kind == Kind::Review {
            &saved.kinds
        } else {
            &later.kinds
        };
        assert_eq!(options, &from[kind], "{kind:?}");
    }
    assert_eq!(read.kinds[&Kind::Review][0].effort, Some(Effort::Medium));
}

/// A file of an earlier release says nothing about who set a value. Its tables are known, and a
/// limit may be a ban, so it stays also when a later release loosens the default.
#[test]
fn a_file_stored_whole_keeps_every_limit_and_frees_the_untouched_tables() {
    let mut whole = stored_whole();
    whole["projects"][TASK]["paused"] = json!(true);
    whole["paused_models"] = json!([{"client": "codex", "model": SOL,
        "since": "2026-12-18T02:00:00+02:00", "reason_code": "operator_hold"}]);
    let later = later();
    let untouched = over(&later, &whole);
    whole["kinds"]["research"][0]["model"] = json!("gemini-4-neon-low");
    let changed = over(&later, &whole);
    for read in [&untouched, &changed] {
        assert!(read.projects[TASK].paused);
        assert!(read.model_paused(PROJECT, AccountClient::Codex, SOL));
        assert!(!read.owner.allow_fable);
        assert_eq!(read.owner.effort_ceiling, Effort::Xhigh);
    }
    assert_eq!(untouched.kinds, later.kinds);
    for (kind, options) in &changed.kinds {
        let own = *kind == Kind::Research;
        assert_eq!(options != &later.kinds[kind], own, "{kind:?}");
    }
    let research = &changed.kinds[&Kind::Research];
    assert_eq!(research[0].model, "gemini-4-neon-low");
    assert_eq!(research.len(), 6);
}

/// The owner does not like the new models and sets the list back by hand.
#[test]
fn a_table_of_an_earlier_release_that_the_owner_chose_stays() {
    let later = later();
    let current = over(&later, &json!({"version": 2}));
    let mut sent = json!(*current);
    sent["kinds"]["review"] = version_1_tables()["review"].take();
    let saved = ActivePolicy::replacement_over(&later, &sent, Some(&current)).unwrap();
    let read = over(&later, &saved.document());
    assert_eq!(read.kinds[&Kind::Review], saved.kinds[&Kind::Review]);
    assert_eq!(read.kinds[&Kind::Review][0].model, SOL);
    assert_eq!(
        read.kinds[&Kind::Research][0],
        later.kinds[&Kind::Research][0]
    );
}

#[test]
fn a_table_given_back_and_a_lifted_pause_leave_the_file() {
    let release = ActivePolicy::release();
    let own = saved(&release, |sent| {
        sent["kinds"]["review"][0]["effort"] = json!("medium");
        sent["projects"][TASK]["paused"] = json!(true);
        sent["owner"]["allow_fable"] = json!(true);
    });
    // The same rule changed twice is still the owner's, also at the default.
    let next = saved(&own, |sent| {
        sent["kinds"]["review"] = json!(release.kinds[&Kind::Review]);
        sent["projects"] = json!({});
        sent["owner"]["allow_fable"] = json!(false);
    });
    let ban = json!({"version": 2, "owner": {"allow_fable": false}});
    assert_eq!(next.document(), ban);
    // Another save does not take the ban for the default.
    let same = saved(&next, |sent| sent["owner"]["effort_ceiling"] = json!("max"));
    let owner = json!({"allow_fable": false, "effort_ceiling": "max"});
    assert_eq!(same.document(), json!({"version": 2, "owner": owner}));
    assert!(!over(&later(), &same.document()).owner.allow_fable);
}

/// The `ade` command and a repair send the file's own document.
#[test]
fn a_document_of_version_2_is_taken_as_written_without_the_releases_tables() {
    let release = ActivePolicy::release();
    let ban = json!({"version": 2, "owner": {"allow_fable": false}});
    let mut sent = ban.clone();
    sent["kinds"]["review"] = json!(release.kinds[&Kind::Review]);
    for current in [Some(&release), None] {
        let saved = ActivePolicy::replacement(&sent, current).unwrap();
        assert_eq!(saved.document(), ban);
        assert_eq!(saved.revision(), release.revision());
    }
}
