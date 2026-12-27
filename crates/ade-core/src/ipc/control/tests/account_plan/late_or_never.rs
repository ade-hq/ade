//! What is printed where a start that a case waits for does not come within the bound: what the core
//! did and decided until then, and whether the start came late or never. The case has failed by then,
//! and nothing here changes that.
use super::*;

/// How long the core is watched after the bound.
const LOOKS_ON: Duration = Duration::from_secs(60);
/// How much of the time before the wait is printed.
const BEFORE: i64 = 30_000;
const MARK: &str = "test.no_start_within_the_bound";

/// `began`: when the case began to wait. Every time is counted from there.
pub(super) fn print(core: &Core, began: i64) {
    let bound = now();
    println!(
        "NO START within {} ms from {}",
        bound - began,
        timestamp(began)
    );
    stands(core);
    steps(core, began, (began - BEFORE, bound));
    let started = core.launches.recv_timeout(LOOKS_ON).is_ok();
    let verdict = if started { "LATE" } else { "NEVER" };
    println!("{verdict}, {} ms from the same time", now() - began);
    stands(core);
    steps(core, began, (bound, i64::MAX));
}

/// The rows of a query with a time and a text, or why there are none: a failed read must not hide
/// the case's own failure.
fn rows(core: &Core, query: &str) -> Vec<(i64, String)> {
    let read = || -> rusqlite::Result<Vec<(i64, String)>> {
        let db = Connection::open(&core.store)?;
        db.busy_timeout(BOUND)?;
        let mut rows = db.prepare(query)?;
        let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    };
    read().unwrap_or_else(|cause| vec![(now(), format!("not read: {cause}"))])
}

/// What keeps the agents waiting now, and what is stored of the accounts' limits.
fn stands(core: &Core) {
    let blocks = "SELECT created_at, skipped FROM account_move_blocks WHERE cleared_at IS NULL";
    let readings = "SELECT read_at, account_id || ' ' || reading FROM account_readings";
    for (what, query) in [("a wait", blocks), ("a reading", readings)] {
        for (at, row) in rows(core, query) {
            let row: String = row.chars().take(1_500).collect();
            println!("  {what} since {}: {row}", timestamp(at));
        }
    }
}

/// Each step with its time: the questions to the client, the decisions of the plan with their
/// reasons, the moves, what stands on the work, and the marks of the trace, which has the notices to
/// the person too.
fn steps(core: &Core, zero: i64, (from, to): (i64, i64)) {
    let mut steps: Vec<(i64, String)> = Vec::new();
    for (at, asked) in core.asked.lock().unwrap().iter() {
        steps.push((*at, format!("Claude is asked {asked}")));
    }
    for (what, query) in [
        ("the plan decides", "SELECT at, data FROM pick_history"),
        (
            "a move begins",
            "SELECT created_at, move_id FROM account_moves",
        ),
        (
            "a move stands",
            "SELECT updated_at, json_array(move_id, state, outcome, failure) FROM account_moves",
        ),
        (
            "the work",
            "SELECT at, kind || ' ' || data FROM task_events WHERE kind LIKE 'worker_%'",
        ),
    ] {
        steps
            .extend((rows(core, query).into_iter()).map(|(at, row)| (at, format!("{what} {row}"))));
    }
    // The times of a trace begin anew with each core, so a mark of now tells what they mean.
    if let Some(service) = core.service.upgrade() {
        service.trace(MARK);
        let at = now();
        let trace = core.trace.0.lock().unwrap().clone();
        let last = |mark| (trace.iter()).rposition(|event| event.stage == Stage::Core(mark));
        let ms = |time: Duration| i64::try_from(time.as_millis()).unwrap();
        let mark = ms(trace[last(MARK).unwrap()].at);
        for event in &trace[last("endpoint.serving").unwrap_or(0)..] {
            let stage = match &event.stage {
                Stage::Core(mark) => (*mark).to_owned(),
                Stage::SpawnBegin | Stage::ProcessCreated | Stage::Exit(_) => {
                    format!("{:?}", event.stage)
                }
                _ => continue,
            };
            steps.push((at + ms(event.at) - mark, format!("{stage} {}", event.tag)));
        }
    } else {
        println!("  the core does not run");
    }
    steps.retain(|(at, _)| (from..to).contains(at));
    steps.sort_by_key(|(at, _)| *at);
    for (at, step) in steps {
        let step: String = step.chars().take(2_500).collect();
        println!("  {:+} ms {step}", at - zero);
    }
}
