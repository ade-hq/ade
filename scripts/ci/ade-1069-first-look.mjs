import { readFileSync, writeFileSync } from "node:fs";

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
  '    eprintln!("FIRST_LOOK tick_enter at={}", now());\n',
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
  '            eprintln!("FIRST_LOOK scan_deferred at={} reason=move_owns_stop end_at={:?}", now(), generation.ended_at);\n',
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
