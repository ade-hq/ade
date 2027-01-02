import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const accountPlan = `${core}/ipc/control/tests/account_plan`;
const silent = `${accountPlan}/standing/stopped_work/orderly_stop/silent_sign_in`;
const prefix =
  "Claude Code did not say who is signed in. adehq will ask again ";
const midnight = Date.parse("2027-01-02T00:00:00Z");

function insert(path, changes) {
  let source = readFileSync(path, "utf8");
  for (const [anchor, replacement] of changes) {
    const matches = source.split(anchor).length - 1;
    assert.equal(matches, 1, `${path}: expected one anchor ${anchor}`);
    source = source.replace(anchor, () => replacement);
  }
  writeFileSync(path, source);
}

function overlay() {
  const gateSetup =
    "    team.core.service().accounts.proofs.age(MINUTE);\n    under_lock";
  const giverRecord = '    println!("at the stop: {record}");';
  insert(`${silent}.rs`, [
    [
      "fn client_says(account: &Account, method: &str) {",
      `// Hosted proof overlay. Stage the first gate before the original waits start.
async fn probe_before_gate(seconds_before_midnight: i64) {
    static FIRST_GATE: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(true);
    if std::env::var_os("ADE_1258_OVERNIGHT").is_none()
        || !FIRST_GATE.swap(false, std::sync::atomic::Ordering::Relaxed)
    {
        return;
    }
    let midnight = parse_limit_timestamp("2027-01-02T00:00:00Z").unwrap();
    let target = midnight - seconds_before_midnight * 1000;
    let wall = now();
    let started = Instant::now();
    assert!(wall < target, "ADE1258 setup missed its simulated gate window");
    while now() < target {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "ADE1258 simulated wall clock did not reach its gate window"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let at = now();
    let elapsed = i64::try_from(started.elapsed().as_millis()).unwrap();
    assert!((at - wall - elapsed).abs() < 250, "ADE1258 wall clock did not advance with monotonic time");
    assert!(at < target + 500, "ADE1258 simulated gate window was missed");
    println!("ADE1258 gate {}", json!({"at": at, "elapsed_ms": elapsed}));
}

fn probe_stop(record: &Value, giver: &str) {
    if std::env::var_os("ADE_1258_PROOF").is_some() {
        println!("ADE1258 stop {}", json!({
            "at": millis(&record["at"]),
            "until": millis(&record["until"]),
            "giver": giver,
        }));
    }
}

fn client_says(account: &Account, method: &str) {`,
    ],
    [
      gateSetup,
      gateSetup.replace("    under_lock", "    probe_before_gate(2).await;\n    under_lock"),
    ],
    [
      giverRecord,
      `    if std::env::var_os("ADE_1258_PROOF").is_some() {
        probe_stop(&record, &work.told(&team.core)[0].1);
    }
${giverRecord}`,
    ],
  ]);

  const noLaunch = `        "a session began on the account whose client said nothing, a key {key}"
    );`;
  const askedPath = `${silent}/asked_once.rs`;
  const source = readFileSync(askedPath, "utf8");
  const waitCheck = ["ASKS_AGAIN", "&asks"]
    .map((word) => `        (person_reads(&team, ${word}) > 0).then_some(())`)
    .filter((line) => source.includes(line));
  assert.equal(waitCheck.length, 1, "expected exactly one existing notice predicate");
  insert(askedPath, [
    [
      gateSetup,
      gateSetup.replace("    under_lock", "    probe_before_gate(5).await;\n    under_lock"),
    ],
    [
      noLaunch,
      `${noLaunch}
    let mut probe_captured = false;
    if std::env::var_os("ADE_1258_PROOF").is_some() {
        println!("ADE1258 no_launch");
        probe_stop(&work.rows(&team.core)[0], &work.told(&team.core)[0].1);
    }`,
    ],
    [
      waitCheck[0],
      `        if !probe_captured && std::env::var_os("ADE_1258_PROOF").is_some() {
            let shown = team.core.service().notifications.test_shown();
            if let Some(text) = shown.iter().find(|text| text.contains("${prefix}")) {
                println!("ADE1258 capture {}", json!({"at": now(), "text": text}));
                probe_captured = true;
            }
        }
${waitCheck[0]}`,
    ],
  ]);

  insert(`${core}/notifications/stopped.rs`, [
    [
      "        let text = why.text(after, &Local::now(), language);",
      `        let clock = Local::now();
        let text = why.text(after, &clock, language);
        #[cfg(test)]
        if std::env::var_os("ADE_1258_PROOF").is_some() && text.contains("${prefix}") {
            println!("ADE1258 render {}", serde_json::json!({
                "at": clock.timestamp_millis(),
                "offset": clock.offset().local_minus_utc(),
                "until": after.until.as_deref(),
                "text": text,
            }));
        }`,
    ],
  ]);

  const due = "        let until = skip.until.as_deref().and_then(parse_limit_timestamp);";
  insert(`${core}/pty/lifecycle/managed_plan/silence.rs`, [
    [
      due,
      `${due}
        #[cfg(test)]
        if std::env::var_os("ADE_1258_PROOF").is_some()
            && let Some(until) = until.filter(|until| *until <= at)
        {
            println!("ADE1258 due {}", serde_json::json!({"at": at, "until": until}));
        }`,
    ],
  ]);
}

function verify(kind, logFile, status) {
  const log = readFileSync(logFile, "utf8");
  const total = /^test result: ok\. 1 passed; 0 failed; 0 ignored;/m;
  if (kind === "red") {
    assert.equal(status, 101, "baseline must fail the original fixture");
    const source = readFileSync(`${accountPlan}.rs`, "utf8").split("\n");
    const start = source.findIndex((line) => line.startsWith("async fn wait<T>"));
    assert.ok(start >= 0, "original wait function disappeared");
    const offset = source.slice(start, start + 15).findIndex((line) =>
      line.includes('assert!(Instant::now() < until, "waiting for {message}");'),
    );
    assert.ok(offset >= 0, "original assertion disappeared");
    const line = start + offset + 1;
    assert.match(
      log,
      new RegExp(
        `panicked at (?:crates/ade-core/)?src/ipc/control/tests/account_plan\\.rs:${line}:\\d+:`,
      ),
    );
    assert.match(log, /^waiting for the person's notice$/m);
    assert.match(log, /^test result: FAILED\. 0 passed; 1 failed; 0 ignored;/m);
    assert.equal((log.match(/panicked at /g) ?? []).length, 1);
  } else {
    assert.equal(status, 0);
    assert.match(log, total);
    assert.doesNotMatch(log, /panicked at /);
  }
  if (kind === "unit" || kind === "shared") return;

  const records = (name) =>
    [...log.matchAll(new RegExp(`^ADE1258 ${name} (.+)$`, "gm"))].map((match) =>
      JSON.parse(match[1]),
    );
  const [stop] = records("stop");
  assert.ok(stop, "missing stop journal observation");
  assert.ok(Number.isFinite(stop.at) && Number.isFinite(stop.until));
  assert.ok(stop.at < stop.until);
  const overnight = kind === "red" || kind === "green" || kind === "giver-night";
  const date = (ms) => new Date(ms).toISOString().slice(0, 10);
  const time = (ms) => new Date(ms).toISOString().slice(11, 16);
  const expectedGiver = overnight
    ? `${date(stop.until)} ${time(stop.until)}`
    : time(stop.until);
  assert.ok(stop.giver.includes(`${prefix}at ${expectedGiver}.`), "wrong giver sentence");

  if (overnight) {
    const gates = records("gate");
    assert.equal(gates.length, 1);
    assert.ok(gates[0].at <= stop.at && stop.at < midnight);
    assert.equal(date(stop.at), "2027-01-01");
    assert.equal(date(stop.until), "2027-01-02");
  } else {
    assert.equal(date(stop.at), date(stop.until));
  }
  if (kind.startsWith("giver-")) return;
  assert.match(log, /^ADE1258 no_launch$/m);

  const [render] = records("render");
  assert.ok(render, "missing desktop render");
  assert.equal(render.offset, 0);
  assert.equal(Date.parse(render.until), stop.until);
  assert.ok(stop.at <= render.at && render.at < stop.until);
  if (overnight) assert.ok(render.at < midnight);
  const expectedDesktop = overnight
    ? `on Jan 2, ${time(stop.until)}`
    : `at ${time(stop.until)}`;
  assert.ok(render.text.endsWith(`${prefix}${expectedDesktop}.`), "wrong desktop sentence");

  const [capture] = records("capture");
  assert.ok(capture, "missing in-process desktop capture");
  assert.equal(capture.text, render.text);
  assert.ok(render.at <= capture.at);
  const due = records("due").find((record) => record.until === stop.until);
  assert.ok(due && due.at >= stop.until, "missing actual look at the scheduled time");
  if (overnight) assert.ok(due.at >= midnight);
  console.log(`ADE1258 ${kind} verified stop, render, capture, and due look`);
}

const [command, kind, log, status] = process.argv.slice(2);
if (command === "overlay") {
  overlay();
} else if (command === "verify") {
  assert.ok(
    ["red", "green", "same-day", "giver-night", "giver-day", "shared", "unit"].includes(kind),
    `unknown proof: ${kind}`,
  );
  verify(kind, log, Number(status));
} else {
  throw new Error(`Unknown command: ${command}`);
}
