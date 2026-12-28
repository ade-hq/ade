import { readFileSync, writeFileSync } from "node:fs";

function replace(path, before, after) {
  const source = readFileSync(path, "utf8");
  if (source.split(before).length !== 2) {
    throw new Error(`Expected one proof site in ${path}`);
  }
  writeFileSync(
    path,
    source.replace(before, () => after),
  );
}

const mode = process.argv[2];
const scene =
  "crates/ade-core/src/ipc/control/tests/account_plan/dispatch_wake.rs";
if (mode === "live-source") {
  replace(
    scene,
    `    // Keep the account choice, with no live session for the periodic gate reader.
    let stopped = team
        .owner
        .mutation("agent.stop", stop(&first), Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    let pid = u32::try_from(first["terminal"]["process"]["pid"].as_u64().unwrap()).unwrap();
    wait("the initial Antigravity process to exit", || {
        core.machine.identity_of(pid).is_none().then_some(())
    })
    .await;
`,
    "",
  );
} else if (mode === "without-preflight") {
  replace(
    "crates/ade-core/src/pty/lifecycle/roles.rs",
    `                let read = antigravity
                    .as_ref()
                    .map(|proof| proof.account.account.id.as_str());
                press.route(
                    service,
                    store,
                    (&attempt.excluded, read),
                    &mut attempt.pressed,
                )`,
    `                press.route(
                    service,
                    store,
                    (&attempt.excluded, None),
                    &mut attempt.pressed,
                )`,
  );
} else if (mode !== "ended-source") {
  throw new Error(`Unknown preflight proof arm: ${mode}`);
}

replace(
  "crates/ade-core/src/accounts/agy_usage.rs",
  '    let spec = launch_spec(platform, env, program, ["usage", "--json"], "agy_usage")?;',
  `    let spec = launch_spec(platform, env, program, ["usage", "--json"], "agy_usage")?;
    #[cfg(test)]
    let spec = {
        let mut spec = spec;
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let frames = if name == "ade-gate-clock" {
            String::from("watch_gates")
        } else {
            std::backtrace::Backtrace::force_capture()
                .to_string()
                .lines()
                .filter(|line| {
                    line.contains("::read_launch_antigravity")
                        || line.contains("::read_limits_for_start")
                        || line.contains("::read_account_limits")
                        || line.contains("::check_start_gates_with_read")
                        || line.contains("::read_recovery_charge_limits")
                        || line.contains("::read_for_check")
                        || line.contains("::refresh_antigravity_for_start")
                })
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(" | ")
        };
        spec.env.set("ADE_TEST_AGY_READ_CALLER", format!("{name}: {frames}"));
        spec
    };`,
);
replace(
  scene,
  `                    if reads.fetch_add(1, Ordering::AcqRel) == 0 {
                        asked.send(()).unwrap();
                        kept.lock()`,
  `                    let n = reads.fetch_add(1, Ordering::AcqRel) + 1;
                    let caller = ctx
                        .environment()
                        .get(OsStr::new("ADE_TEST_AGY_READ_CALLER"))
                        .expect("usage read caller was not marked");
                    println!("Antigravity usage read {n}: {}", caller.to_string_lossy());
                    if n == 1 {
                        asked.send(()).unwrap();
                        kept.lock()`,
);
