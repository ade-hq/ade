import { readFileSync, writeFileSync } from "node:fs";

const [mode] = process.argv.slice(2);
if (mode !== "forced" && mode !== "loaded") {
  throw new Error("Expected forced or loaded mode");
}

function insertOnce(text, anchor, insertion) {
  const parts = text.split(anchor);
  if (parts.length !== 2) throw new Error(`Expected one anchor for ${anchor}`);
  return parts[0] + anchor + insertion + parts[1];
}

const duty = "crates/ade-core/src/supervisor/duty.rs";
let trace = readFileSync(duty, "utf8").replaceAll("\r\n", "\n");
trace = insertOnce(
  trace,
  "pub(crate) fn tick(service: &Arc<Service>) {\n",
  mode === "forced"
    ? '    eprintln!("FIRST_LOOK tick_enter at={}", now());\n'
    : '    if service.recovery.tick_ms == 600_000 { eprintln!("FIRST_LOOK tick_enter at={}", now()); }\n',
);
trace = insertOnce(
  trace,
  "    let Ok(_turn) = service.recovery.running.try_lock() else {\n",
  '        eprintln!("FIRST_LOOK tick_deferred at={} reason=writer_busy", now());\n',
);
trace = insertOnce(
  trace,
  "    if service.recovery.scan.swap(false, Ordering::AcqRel) {\n",
  '        eprintln!("FIRST_LOOK scan_began at={}", now());\n',
);
trace = insertOnce(
  trace,
  "        if moving_after_stop(service, store, &role.id, terminal)? {\n",
  '            eprintln!("FIRST_LOOK scan_deferred at={} terminal={} gate_moves={} end_at={:?}", now(), terminal, service.pty.gate_moves(terminal), generation.ended_at);\n',
);
trace = insertOnce(
  trace,
  "        open(service, store, &policy, &role, &generation, cause)?;\n",
  '        eprintln!("FIRST_LOOK episode_written at={} end_at={:?}", now(), generation.ended_at);\n',
);
trace = insertOnce(
  trace,
  "    let began = now();\n",
  '    eprintln!("FIRST_LOOK look_began at={began} opened_at={} due_at={:?} previous_wait={:?}", episode.opened_at, episode.due_at, episode.wait_reason);\n',
);
trace = insertOnce(
  trace,
  "        .recover_role(service, store, &episode, &op_id, duty);\n",
  `    let wait = match &result {
        Attempt::Wait { reason, .. } => *reason,
        Attempt::Later => "later",
        Attempt::Started { .. } => "started",
        Attempt::GiveUp(_) => "gave_up",
        Attempt::Cancel(_) => "cancelled",
        Attempt::Failed(_) => "failed",
    };
    eprintln!("FIRST_LOOK look_returned at={} elapsed_ms={} wait={wait}", now(), now().saturating_sub(began));
`,
);
writeFileSync(duty, trace);

const roles = "crates/ade-core/src/pty/lifecycle/roles/recovery.rs";
const recovery = readFileSync(roles, "utf8").replaceAll("\r\n", "\n");
writeFileSync(
  roles,
  insertOnce(
    recovery,
    "                    if managed_plan::start_fresh_on(&mut request, &pick) {\n                        continue;\n                    }\n",
    '                    eprintln!("FIRST_LOOK recovery_handover_began at={}", now());\n',
  ),
);

const gates = "crates/ade-core/src/pty/lifecycle/gates.rs";
let gateTrace = readFileSync(gates, "utf8").replaceAll("\r\n", "\n");
if (mode === "forced") {
  gateTrace = insertOnce(
    gateTrace,
    "                    // The exit was published while the move still owned the stop.\n",
    '                    #[cfg(test)]\n                    self.pass_gate(&format!("{}/first-look", session.id));\n',
  );
}
gateTrace = insertOnce(
  gateTrace,
  "                    let db = store.lock().expect(\"store poisoned\");\n                    drop(moving);\n",
  `                    #[cfg(test)]
                    {
                        let at = now();
                        let end_at = db.generation(&session.id, target.generation)
                            .ok().flatten().and_then(|generation| generation.ended_at);
                        let since_end_ms = end_at.map(|end| at.saturating_sub(end));
                        eprintln!("FIRST_LOOK gate_released at={at} terminal={} end_at={end_at:?} since_end_ms={since_end_ms:?} gate_moves={}", session.id, self.gate_moves(&session.id));
                    }
`,
);
writeFileSync(gates, gateTrace);

if (mode === "forced") {
  trace = insertOnce(
    trace,
    "    passes: std::sync::atomic::AtomicU64,\n",
    "    #[cfg(test)]\n    first_look_gate_deferrals: std::sync::atomic::AtomicU64,\n",
  );
  trace = insertOnce(
    trace,
    "            passes: std::sync::atomic::AtomicU64::default(),\n",
    "            #[cfg(test)]\n            first_look_gate_deferrals: std::sync::atomic::AtomicU64::default(),\n",
  );
  trace = insertOnce(
    trace,
    "impl Duty {\n",
    `    #[cfg(test)]
    pub(crate) fn first_look_gate_deferrals(&self) -> u64 {
        self.first_look_gate_deferrals.load(Ordering::Acquire)
    }

`,
  );
  trace = insertOnce(
    trace,
    "        if moving_after_stop(service, store, &role.id, terminal)? {\n",
    `            #[cfg(test)]
            if service.pty.gate_moves(terminal) {
                service.recovery.first_look_gate_deferrals.fetch_add(1, Ordering::AcqRel);
            }
`,
  );
  writeFileSync(duty, trace);

  const standing = "crates/ade-core/src/pty/standing.rs";
  writeFileSync(
    standing,
    insertOnce(
      readFileSync(standing, "utf8").replaceAll("\r\n", "\n"),
      "/// What the cases read and move instead of waiting for a clock.\n#[cfg(test)]\nimpl Manager {\n",
      `    pub(crate) fn park_first_look_gate_of(&self, terminal: &str) -> Arc<Gate> {
        self.park(&format!("{terminal}/first-look"))
    }

`,
    ),
  );
  const caseFile =
    "crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/no_account.rs";
  writeFileSync(
    caseFile,
    readFileSync(caseFile, "utf8") +
      readFileSync(new URL("./ade-1069-first-look.rs", import.meta.url), "utf8"),
  );
} else {
  writeFileSync(
    "scripts/ci/ade-1069-core-results.mjs",
    readFileSync(new URL("./ade-1069-core-results.mjs", import.meta.url)),
  );
}
