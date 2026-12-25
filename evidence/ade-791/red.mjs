import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const mode = process.argv[2];
const product = resolve("product");
const logs = resolve("receipts");
mkdirSync(logs, { recursive: true });

const src = "crates/ade-core/src/";
const local = src + "agents/opencode/local.rs";
const monitor = src + "agents/opencode/monitor.rs";
const roles = src + "pty/lifecycle/roles.rs";
const review = src + "tasks/vendors.rs";
const client = "crates/ade-core/tests/opencode_real.rs";
const field = "ui/src/core/LocalServerField.tsx";
const ui = "ui/e2e/local-server.spec.ts";
const tab = "ui/e2e/local-role-tab.spec.ts";
const choice = "the server sets the choices";
const stopped = "a stopped server leaves the model";
const list = "a_list_is_authoritative_and_only_explicit_refusals_prevent_start";
const keys =
  "only_the_private_server_gets_the_key_and_the_tool_keeps_the_owners_proxy";
const move =
  "a_dead_move_target_leaves_the_source_and_resume_keeps_its_server_session";
const enabled = "await expect(start).toBeEnabled();";
const disabled = "await expect(start).toBeDisabled();";
const localTest = (name, before, after, needle, offset = 0) => [
  name,
  list,
  local,
  needle,
  [[local, before, after]],
  offset,
];
const change = (name, before, after, needle, count = 0) => [
  name,
  choice,
  ui,
  needle,
  [[field, before, after]],
  0,
  count,
];
const cases = {
  rust: [
    [
      localTest(
        "window-floor",
        "tokens < MINIMUM",
        "tokens < 1",
        "check(Some(MINIMUM - 1),",
      ),
      [
        "review-maker",
        "a_local_name_does_not_identify_a_review_provider",
        review,
        'vendor(AccountClient::OpenCode2, Some("ade-local/claude-opus"))',
        [
          [
            review,
            'model.starts_with("ade-local/")',
            'model.starts_with("other/")',
          ],
        ],
        -1,
      ],
      [
        "answer-cut",
        "only_the_shown_local_session_stands_and_keeps_its_first_refusal",
        monitor,
        'hear("ses_fixture", "session.step.failed", "")',
        [
          [
            monitor,
            "state.partial_reply = true",
            "state.partial_reply = false",
          ],
        ],
        -1,
      ],
      [
        "history",
        "history_belongs_to_the_address_and_model_even_after_a_key_change",
        local,
        "assert_eq!(destination(&input, Some(&saved)).unwrap().id, saved.id);",
        [
          [
            local,
            "old.model == input.model &&",
            "old.key_id == input.key_id &&",
          ],
        ],
      ],
    ],
    [
      localTest(
        "no-tools",
        "model.tools == Some(false)",
        "model.tools == Some(true)",
        "check(None, Some(false))",
      ),
      [
        "vllm",
        "only_absence_of_a_list_allows_a_typed_name",
        local,
        "assert_eq!(listed[1].context, Some(6043));",
        [[local, 'item["max_model_len"]', 'item["unknown_length"]']],
      ],
      [
        "approval",
        "an_agents_server_request_needs_approval_before_discovery",
        src + "ipc/control/tests/account_plan/team_dialogue.rs",
        'assert_eq!(pending["error"]["code"], "approval_required"',
        [
          [
            roles,
            "if role.local.is_some() && !is_person(&receipt.request.principal)",
            "if role.local.is_none() && !is_person(&receipt.request.principal)",
          ],
        ],
      ],
    ],
    [
      localTest(
        "small-warning",
        "tokens < MINIMUM",
        "tokens < DEFAULT_CONTEXT",
        "assert_eq!(check(Some(24000),",
      ),
    ],
  ],
  browser: [
    [
      change(
        "unknown-window",
        "item.context ?? Infinity",
        "item.context ?? 0",
        enabled,
      ),
      [
        "stopped-words",
        stopped,
        tab,
        'await expect(source.getByRole("alert")).toHaveText(stopped)',
        [
          [
            "ui/src/core/RoleTabHeader.tsx",
            "return server.stopped;",
            "return server.server;",
          ],
          [
            "ui/src/core/StartError.tsx",
            "strings.terminal.single.local.stopped",
            "strings.terminal.single.local.server",
          ],
        ],
      ],
    ],
    [
      change(
        "unknown-tools",
        "item.tools !== false",
        "item.tools === true",
        enabled,
        1,
      ),
    ],
    [
      change(
        "confirm-tools",
        "item.tools !== false",
        "item.tools !== false && (item.tools !== null || window.confirm('Tools?'))",
        enabled,
        1,
      ),
    ],
    [change("small-window", ">= minimum", ">= 32000", enabled, 1)],
    [change("no-tools", "item.tools !== false", "true", disabled, 2)],
    [change("too-short", ">= minimum", ">= 0", disabled, 1)],
    [
      [
        "start-label",
        "the start button follows a different client",
        ui,
        'await expect(start).toHaveAccessibleName("Запустить Qwen Code");',
        [
          [
            "ui/src/core/SingleAgent.tsx",
            "text.startClient(strings.accounts.clients[startClient()])",
            "text.start",
          ],
        ],
      ],
    ],
    [
      [
        "auto-select",
        "the only usable model is selected after checking the server",
        ui,
        ').toHaveText("unknown");',
        [[field, "previous?.id ?? only?.id ??", "previous?.id ??"]],
      ],
    ],
    [
      [
        "placeholder",
        choice,
        ui,
        ').toHaveText("Выберите модель");',
        [
          [
            field,
            "label: strings.core.pickPolicy.chooseModel",
            "label: text.model",
          ],
        ],
      ],
    ],
    [
      [
        "manual-entry",
        "a typed model is available only without a list",
        ui,
        enabled,
        [[field, ": answer.models === null", ": false"]],
      ],
    ],
    [
      [
        "platform",
        "an unsupported system explains the disabled start",
        ui,
        "await expect(fields.getByText(/OpenCode на Windows/)).toBeVisible();",
        [[field, "when={props.support.qualified}", "when={true}"]],
      ],
    ],
  ],
  real: [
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
            "Some(role) if role.local.is_some() && args.account_id.is_none() => Ok(false),",
            "Some(role) if role.local.is_some() && args.account_id.is_none() => Ok(true),",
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
  if (mode === "rust") return;
  const [command, args] =
    mode === "browser"
      ? ["bun", ["run", "build"]]
      : [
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
        ];
  const result = run(command, args, label);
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
  const [command, args] =
    mode === "browser"
      ? [
          "bun",
          [
            "run",
            "e2e:browser",
            "--project=chromium",
            "--workers=1",
            "--reporter=list",
            "--grep",
            test,
            file,
          ],
        ]
      : mode === "rust"
        ? [
            "cargo",
            [
              "test",
              "--locked",
              "-p",
              "ade-core",
              "--features",
              "sandbox",
              "--lib",
              test,
              "--",
              "--nocapture",
            ],
          ]
        : [process.env.CASES, ["--ignored", "--nocapture", "--exact", test]];
  const { output, status } = run(
    command,
    args,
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
  const anchor = file + ":" + (at + 1 + offset);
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

const rounds = cases[mode];
const baseline = new Map(rounds.flat().map((probe) => [probe[1], probe]));
if (mode === "browser") build("baseline");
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
