import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const mode = process.argv[2];
const product = resolve("product");
const logs = resolve("receipts");
mkdirSync(logs, { recursive: true });

const src = "crates/ade-core/src/";
const local = src + "agents/opencode/local.rs";
const client = "crates/ade-core/tests/opencode_real.rs";
const keys =
  "only_the_private_server_gets_the_key_and_the_tool_keeps_the_owners_proxy";
const move =
  "a_dead_move_target_leaves_the_source_and_resume_keeps_its_server_session";
const cases = {
  real: [
    [
      [
        "versioned-catalogue",
        keys,
        client,
        '"the catalogue lives under /v1"',
        [
          [
            local,
            'models.is_some() || url.path() != "/"',
            'models.is_some() || url.path() == "/"',
          ],
        ],
      ],
    ],
    [
      [
        "provider",
        "an_accountless_role_gets_its_answer_from_the_chosen_server_and_model",
        client,
        '"the chosen server must start: {started}"',
        [
          [
            local,
            'settings["providers"] = json!({(PROVIDER): provider});',
            'settings["providers"] = json!({});',
          ],
        ],
        -2,
      ],
      [
        "auth",
        keys,
        client,
        '"the server accepted the key"',
        [
          [
            local,
            "env.set(KEY_ENV, key_text(&secret).map_err(|_| Refusal::LocalKey)?);",
            "let _ = key_text(&secret);",
          ],
        ],
        -2,
      ],
    ],
    [
      [
        "shell",
        keys,
        client,
        'project.path.join("tool-ok").exists(),',
        [
          [
            src + "agents/opencode/tool-environment.mjs",
            "delete env.ADE_OPENCODE_LOCAL_KEY;",
            "void env.ADE_OPENCODE_LOCAL_KEY;",
          ],
        ],
        -1,
      ],
      [
        "plan",
        move,
        client,
        '"local resume bypasses the plan: {resumed}"',
        [
          [
            src + "pty/lifecycle/managed_plan/route.rs",
            "args.account_id.is_none() =>\n        {\n            Ok(false)",
            "args.account_id.is_none() =>\n        {\n            Ok(true)",
          ],
          [
            src + "pty/lifecycle/managed_plan/route.rs",
            "if !press.goes_on(store)? {",
            "if press.role.local.is_none() && !press.goes_on(store)? {",
          ],
        ],
        -2,
      ],
    ],
    [
      [
        "early-stop",
        move,
        client,
        'assert_eq!(bench.state(&project), "waiting_input");',
        [
          [
            src + "pty/lifecycle/handovers.rs",
            "plan_successor(service, role, terminal, location, &project_record, &row)?;",
            "self.stop_role_process(service, store, &session, None, None)?;\n            plan_successor(service, role, terminal, location, &project_record, &row)?;",
          ],
        ],
      ],
    ],
  ],
};

function run(command, args, label) {
  const result = spawnSync(command, args, {
    cwd: product,
    encoding: "utf8",
    env: { ...process.env, CARGO_TERM_COLOR: "never", FORCE_COLOR: "0" },
    maxBuffer: 32 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  const output = result.stdout + result.stderr;
  writeFileSync(join(logs, label + ".log"), output);
  return { output, status: result.status };
}

function build(label) {
  const result = run(
    "cargo",
    [
      "test",
      "--offline",
      "--locked",
      "-p",
      "ade-core",
      "--features",
      "test-loopback",
      "--test",
      "opencode_real",
      "--no-run",
    ],
    label,
  );
  if (result.status !== 0) {
    console.log(result.output);
    throw Error("build failed for " + label);
  }
}

function read(file) {
  return readFileSync(join(product, file), "utf8");
}

function check(probe, clean) {
  const [name, test, file, needle, , offset = 0, count = 0] = probe;
  const { output, status } = run(
    process.env.CASES,
    ["--ignored", "--nocapture", "--exact", test],
    clean ? "clean-" + test.replaceAll(" ", "-") : name,
  );
  if (clean) {
    if (status !== 0 || !/1 passed/.test(output)) {
      console.log(output);
      throw Error("clean run failed for " + test);
    }
    console.log("BASELINE OK " + test);
    return true;
  }
  const lines = read(file).split("\n");
  const start = lines.findIndex((line) => line.includes(test));
  const at = lines.flatMap((line, index) =>
    index > start && line.includes(needle) ? [index] : [],
  )[count];
  if (start < 0 || at === undefined)
    throw Error("missing assertion for " + name);
  let anchor = file + ":" + (at + 1 + offset);
  // Without its key the server refuses the client, which some builds show only
  // as a start that ADE refuses: the case then stops at its start.
  if (name === "auth" && !output.includes(anchor + ":")) {
    const call = lines.findIndex((line) =>
      line.includes('assert_eq!(response["ok"], true, "{op}: {response}");'),
    );
    if (call >= 0 && output.includes('"reason":"local_route"'))
      anchor = file + ":" + (call + 1);
  }
  if (
    status !== 0 &&
    status !== null &&
    /1 failed/.test(output) &&
    output.includes(anchor + ":")
  ) {
    console.log("EXPECTED RED " + name + " " + test + " " + anchor);
    return true;
  }
  console.error("INCONCLUSIVE " + name + " at " + anchor + "\n" + output);
  return false;
}

// The review mends: the new cases on the unmended product, each red at its own assertion.
function review() {
  const found = [
    [
      "preview",
      "a_preview_continues_only_in_the_same_local_home",
      client,
      'assert_eq!(change["resume"]["available"], false, "{change}");',
      [],
    ],
    [
      "model-path",
      "a_model_named_by_its_absolute_path_reaches_the_server_verbatim",
      client,
      'assert_eq!(answer["ok"], true, "the server listed this path: {answer}");',
      [],
    ],
    [
      "mcp-environment",
      "a_catalogue_mcp_server_gets_neither_the_model_key_nor_the_server_password",
      client,
      'assert_eq!(observations, [empty, empty], "local, then account");',
      [],
    ],
  ];
  const failed = [];
  for (const probe of found) {
    if (!check(probe, false)) failed.push(probe[0]);
    const output = read_log(probe[0]);
    const at = output.indexOf("panicked at");
    if (at >= 0) console.log(output.slice(at, at + 1500));
  }
  // Mend (f): with a dead server the unmended tab never says that it did not
  // answer, and the client gives up on its own.
  const waited = run(
    process.env.CASES,
    ["--ignored", "--nocapture", "--exact", move],
    "retry",
  );
  const said = "timed out waiting: the tab says that the server did not answer";
  if (waited.status !== 0 && waited.output.includes(said))
    console.log("EXPECTED RED retry " + move);
  else {
    console.log(waited.output);
    failed.push("retry");
  }
  // Mend (d) rests on the client sending the name on as it is: the same case
  // with the filter of a leading slash taken out, which has to pass.
  const before = read(local);
  const filter = "        .filter(|_| !local.model.starts_with('/'))\n";
  if (before.split(filter).length !== 2) throw Error("ambiguous path filter");
  try {
    writeFileSync(join(product, local), before.replace(filter, ""));
    build("build-verbatim");
    const { output, status } = run(
      process.env.CASES,
      ["--ignored", "--nocapture", "--exact", found[1][1]],
      "verbatim",
    );
    if (status === 0 && /1 passed/.test(output))
      console.log("VERBATIM OK: the client sent /models/x to the server as is");
    else {
      console.log(output);
      failed.push("verbatim");
    }
  } finally {
    writeFileSync(join(product, local), before);
  }
  if (failed.length) throw Error("missing evidence for " + failed.join(", "));
}

function read_log(label) {
  return readFileSync(join(logs, label + ".log"), "utf8");
}

if (mode === "review") {
  review();
  process.exit(0);
}

const rounds = cases[mode];
const baseline = new Map(rounds.flat().map((probe) => [probe[1], probe]));
for (const probe of baseline.values()) check(probe, true);
const failures = [];
for (const round of rounds) {
  const original = new Map();
  try {
    for (const [name, , , , changes] of round) {
      for (const [file, before, after] of changes) {
        const text = read(file);
        if (text.split(before).length !== 2 || before === after)
          throw Error("ambiguous change for " + name);
        if (!original.has(file)) original.set(file, text);
        writeFileSync(join(product, file), text.replace(before, after));
      }
    }
    build("build-" + round[0][0]);
    for (const probe of round)
      if (!check(probe, false)) failures.push(probe[0]);
  } finally {
    for (const [file, text] of original)
      writeFileSync(join(product, file), text);
  }
}
if (failures.length) throw Error("missing evidence for " + failures.join(", "));
