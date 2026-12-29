import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { createConnection } from "node:net";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";

const [root, instance, binary, complete] = process.argv.slice(2);
const output = process.env.ADE_E2E_OUT;
const features = [
  "agents",
  "accounts",
  "usage",
  "control",
  "tasks",
  "sandbox",
  "create_project",
];
const receiptOps = new Set([
  "account.create",
  "account.move",
  "agent.relaunch",
  "agent.start",
  "agent.stop",
  "project.create",
  "project.create_sandbox",
  "project.register",
  "sprint.create",
  "sprint.start",
  "task.create",
]);

function uuidv7() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = (bytes[6] & 0x0f) | 0x70;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = bytes.toString("hex");
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
}

async function owner(op, args = {}) {
  // Sandbox creation is negotiated only on the owner's native IPC connection.
  const socket = createConnection(join(root, "run", "core.sock"));
  socket.setTimeout(30_000, () => {
    socket.destroy(new Error(`The local core did not answer ${op}`));
  });
  const input = socket[Symbol.asyncIterator]();
  let pending = Buffer.alloc(0);
  const exchange = async (frame) => {
    const payload = Buffer.from(JSON.stringify(frame));
    const header = Buffer.alloc(5);
    header.writeUInt32BE(payload.length + 1);
    socket.write(Buffer.concat([header, payload]));
    for (;;) {
      if (pending.length >= 5) {
        const end = 4 + pending.readUInt32BE();
        if (pending[4] !== 0 || end < 5)
          throw new Error("The local core sent an invalid JSON frame");
        if (pending.length >= end) {
          const reply = JSON.parse(pending.toString("utf8", 5, end));
          pending = pending.subarray(end);
          return reply;
        }
      }
      const { value, done } = await input.next();
      if (done) throw new Error(`The local core disconnected during ${op}`);
      pending = Buffer.concat([pending, value]);
    }
  };
  try {
    await once(socket, "connect", { signal: AbortSignal.timeout(10_000) });
    const welcome = await exchange({
      t: "hello",
      protocol: { versions: [1] },
      client: { name: "ade-display-pass", version: "1" },
      features,
      auth: { scheme: "peer" },
    });
    if (welcome.t !== "welcome")
      throw new Error("Capture core refused the handshake");
    if (
      op === "project.create_sandbox" &&
      !welcome.features.includes("sandbox")
    )
      throw new Error(
        "The local capture core did not offer the sandbox feature",
      );
    const reply = await exchange({
      t: "req",
      id: 1,
      op,
      args,
      ...(receiptOps.has(op) ? { op_id: uuidv7() } : {}),
    });
    if (reply.t !== "res" || reply.id !== 1 || !reply.ok)
      throw new Error(
        `${op} refused: ${reply.error?.code ?? "unexpected frame"}`,
      );
    return reply.result;
  } finally {
    socket.destroy();
  }
}
const git = (cwd, ...args) =>
  execFileSync("git", ["-C", cwd, ...args], { encoding: "utf8" }).trim();

async function until(label, probe, ms = 25_000) {
  const deadline = Date.now() + ms;
  do {
    const result = await probe();
    if (result) return result;
    await delay(150);
  } while (Date.now() < deadline);
  throw new Error(`Timed out waiting for ${label}`);
}

async function save(path, value) {
  await writeFile(path + ".tmp", JSON.stringify(value));
  await rename(path + ".tmp", path);
}

if (complete === "approve") {
  const { approval } = JSON.parse(
    await readFile(join(output, "lan", "display-pass-ready"), "utf8"),
  );
  const result = await owner("control.approval.decide", {
    approval_id: approval,
    decision: "approve",
  });
  if (!["approved", "used"].includes(result.approval.state))
    throw new Error("The pending session request was not approved");
  console.log("Sandbox session approval accepted");
  process.exit(0);
}

await until("the desktop capture core", async () =>
  owner("project.list").catch(() => null),
);
const { project } = await owner("project.create_sandbox");
const project_id = project.id;
const roles = () =>
  owner("role.list", { project_id }).then((result) => result.roles);
const role = async (key) => (await roles()).find((role) => role.key === key);
const terminals = () =>
  owner("terminal.list", { project_id }).then((r) => r.terminals);
const data = join(project.path, ".git", "ade-replay");
await owner("project.set_agent_mode", { project_id, mode: "team" });

async function command(key, words) {
  const path = join(data, `${key}.command`);
  await rm(path + ".result", { force: true });
  await save(path, words);
  if (words[0] === "crash") return;
  const result = await until(
    `${key} ${words.slice(0, 2).join(" ")}`,
    async () => {
      const raw = await readFile(path + ".result", "utf8").catch(() => "");
      return raw && JSON.parse(raw);
    },
  );
  if (!result.ok)
    throw new Error(`${key} ${words.slice(0, 2).join(" ")}: ${result.stderr}`);
  return JSON.parse(result.stdout.trim().split("\n").at(-1));
}

// Replace only the sandbox's scratch recordings. Keep their replay processes
// alive during all eight views, with a real reply and hook/statusline updates.
const usage = {
  input_tokens: 850,
  output_tokens: 230,
  cache_creation_input_tokens: 120,
  cache_read_input_tokens: 410,
};
const waiting = (kind, text) =>
  Array.from({ length: 150 }, () =>
    kind === "idle" ? { kind } : { kind, text },
  );
for (const entry of await roles()) {
  const terminal = (await terminals()).find((t) => t.id === entry.terminal_id);
  if (terminal && ["starting", "running"].includes(terminal.state)) {
    await owner("agent.stop", {
      role_id: entry.id,
      expect_generation: terminal.generation,
    });
  }
  const steps = [
    {
      kind: "prompt",
      text: "Check the sandbox counter and prepare the next handoff.",
    },
    { kind: "reply", text: "The counter is ready for the next check.", usage },
    ...(entry.key === "worker-2"
      ? [{ kind: "limit", reset_after_secs: 3600 }]
      : []),
    ...waiting("idle"),
  ];
  if (entry.key === "worker-2") {
    // The following pause keeps the rate-limit state in the terminal.
    steps.splice(
      3,
      steps.length,
      ...waiting("output", "Waiting for the sandbox quota window."),
    );
  }
  await save(join(data, `${entry.key}.json`), {
    name: entry.title,
    pace_ms: 2500,
    steps,
  });
  await owner("agent.start", {
    project_id,
    role: { key: entry.key, title: entry.title },
    client: "claude_code",
    ...(entry.worktree_id
      ? { cwd: { kind: "worktree", worktree_id: entry.worktree_id } }
      : {}),
  });
}
await until(
  "all five replay terminals",
  async () =>
    (await terminals()).filter(
      (tab) =>
        tab.state === "running" &&
        tab.agent?.model === "ade-replay" &&
        tab.agent?.session.verification === "verified",
    ).length === 5,
);
const team = Object.fromEntries(
  (await roles()).map((entry) => [entry.key, entry]),
);
console.log("Five sandbox replay roles are running");
const tree = (await owner("worktree.list", { project_id })).worktrees.find(
  (entry) => entry.id === team["worker-1"].worktree_id,
);
if (!tree) throw new Error("Sandbox worker worktree is missing");

const { sprint } = await owner("sprint.create", {
  project_id,
  name: "Counter and keyboard release",
  start_date: "2026-12-01",
  end_date: "2027-01-01",
  goal: "Ship a reset button and verify the keyboard path.",
});
await owner("sprint.start", { project_id, sprint_id: sprint.id });

const recording = join(process.env.HOME, "recording", "display-pass");
await mkdir(recording, { recursive: true });
git(
  project.path,
  "remote",
  "add",
  "origin",
  "https://github.com/example-org/ade-display-pass.git",
);
const { policy } = await owner("task.policy.get", { project_id });
await owner("task.policy.set", {
  project_id,
  policy: {
    ...policy,
    target: { branch: "main", remote: null },
    independence: "role",
    ci: { mode: "required", required: [{ check: "gate" }] },
    handin: { pushed: false, ci: { mode: "none" } },
  },
});

const title = "Reset the sandbox counter";
const { task } = await owner("task.create", {
  project_id,
  kind: "implementation",
  title,
  body: "Display the current count and reset it to zero using the keyboard or pointer.",
  board: {
    status: "todo",
    sprint_id: sprint.id,
    labels: ["interface", "keyboard"],
  },
});
const key = task.key;
const run = (role, ...words) => command(role, words);
async function dispatchReturnedRole(task, recipient, purpose) {
  const role = team[recipient];
  const previous = (await terminals()).find(
    (tab) => tab.id === role.terminal_id,
  );
  const result = await run(
    "lead",
    "task",
    "dispatch",
    task.key,
    "--to",
    recipient,
    "--for",
    purpose,
  );
  const queued = result.queued_dispatch;
  if (!previous || queued?.state !== "queued" || result.assignment_id)
    throw new Error(
      `${task.key} queued dispatch has an unexpected generation or assignment`,
    );

  let stop;
  if (["starting", "running"].includes(previous.state)) {
    try {
      stop = await owner("agent.stop", {
        role_id: role.id,
        expect_generation: previous.generation,
        stop_now: true,
      });
    } catch (error) {
      // The new generation may already be admitted after a natural turn end.
      if (error.message !== "agent.stop refused: generation_mismatch")
        throw error;
    }
  }
  if (stop) {
    await until(`${task.key} held dispatch to ${recipient}`, async () => {
      const detail = await owner("task.get", { task: { task_id: task.id } });
      const entry = detail.task.queued_dispatches.find(
        (dispatch) => dispatch.op_id === queued.op_id,
      );
      if (!entry) return false;
      if (
        entry.state !== "queued" ||
        entry.reason !== "stopped_by_person" ||
        entry.assignment_id !== undefined
      )
        throw new Error(
          `${task.key} dispatch after Stop was not held: ${JSON.stringify(entry)}`,
        );
      return true;
    });
    await owner("agent.relaunch", {
      role_id: role.id,
      expect_generation: previous.generation,
      session: "resume",
    });
  }
  await until(`${task.key} assignment to resumed ${recipient}`, async () => {
    const detail = await owner("task.get", { task: { task_id: task.id } });
    const entry = detail.task.queued_dispatches.find(
      (dispatch) => dispatch.op_id === queued.op_id,
    );
    if (entry && !["queued", "admitted"].includes(entry.state))
      throw new Error(
        `${task.key} dispatch settled as ${entry.state}: ${JSON.stringify(entry.error)}`,
      );
    if (
      entry?.state !== "admitted" ||
      detail.task.holder?.holder.role_id !== role.id ||
      detail.task.holder?.assignment_id !== entry.assignment_id
    )
      return false;
    return (await terminals()).some(
      (tab) =>
        tab.id === previous.id &&
        tab.generation === previous.generation + 1 &&
        tab.state === "running" &&
        tab.agent?.session_mode === "resume" &&
        tab.agent.session.verification === "verified",
    );
  });
}
if (task.holder?.holder.role_id !== team.pm.id)
  throw new Error("Owner task creation did not assign planning to the PM");
await run("pm", "task", "dispatch", key, "--to", "lead", "--for", "lead");
await run("lead", "task", "dispatch", key, "--to", "worker-1", "--for", "work");

const note = join(data, "handoff.md");
await writeFile(
  note,
  "The reset path is ready. Please check keyboard focus after clearing the count.\n",
);
await run(
  "worker-1",
  "mail",
  "send",
  "--to",
  "lead",
  "--task",
  key,
  "--text-file",
  note,
);
const question =
  "Keep keyboard focus on Reset after the count returns to zero?";
const { task: followUp } = await owner("task.create", {
  project_id,
  kind: "routine",
  title: "Confirm keyboard focus for the release",
  board: { status: "todo", sprint_id: sprint.id },
});
await writeFile(note, question + "\n");
await run(
  "pm",
  "mail",
  "send",
  "--to",
  "owner",
  "--task",
  followUp.key,
  "--question",
  "--text-file",
  note,
);

const findings = join(data, "findings.json");
const report = join(data, "review.md");
await writeFile(findings, "[]");
await writeFile(
  report,
  "The counter resets from the keyboard and focus stays on Reset.\n",
);
async function handIn(message) {
  await writeFile(join(tree.path, "display-pass.txt"), message + "\n");
  git(tree.path, "add", "display-pass.txt");
  git(
    tree.path,
    "-c",
    "user.name=ADE Fixture",
    "-c",
    "user.email=ade@example.invalid",
    "commit",
    "-qm",
    message,
  );
  const head = git(tree.path, "rev-parse", "HEAD");
  await run(
    "worker-1",
    "task",
    "return",
    key,
    "--ready",
    "--all-done",
    "--summary",
    message,
    "--head",
    head,
  );
  return head;
}
async function approveReview(head) {
  await run(
    "reviewer",
    "review",
    "submit",
    key,
    "--approve",
    "--head",
    head,
    "--findings",
    findings,
    "--report",
    report,
  );
}
const first = await handIn("Implement reset");
await run(
  "lead",
  "task",
  "dispatch",
  key,
  "--to",
  "reviewer",
  "--for",
  "review",
);
await approveReview(first);
// Redispatch the same task, then hand in a different head so the first
// approval becomes stale and remains visible in the review history.
await dispatchReturnedRole(task, "worker-1", "work");
const head = await handIn("Keep focus after reset");
const freshCheck = await owner("merge.check", {
  project_id,
  task_ids: [task.id],
});
if (
  freshCheck.check.members[0]?.items.find(
    (item) => item.name === "review_approved",
  )?.state !== "fail"
)
  throw new Error("The previous approval still covers the changed reset file");
await dispatchReturnedRole(task, "reviewer", "review");
await approveReview(head);

async function gate(checks) {
  for (const [id] of checks) {
    await save(join(recording, `jobs-${id}.json`), {
      id,
      run_id: id,
      run_attempt: 1,
      head_sha: head,
      labels: ["ubuntu-24.04"],
      runner_name: "GitHub Actions 1",
      runner_group_name: "GitHub Actions",
    });
    await save(join(recording, `runs-${id}.json`), {
      id,
      status: "completed",
      run_attempt: 1,
      head_sha: head,
      head_branch: "task-counter",
      event: "push",
      path: ".github/workflows/gate.yml",
      head_repository: { full_name: "example-org/ade-display-pass" },
    });
  }
  await save(join(recording, head + ".json"), [
    {
      check_runs: checks.map(([id, conclusion]) => ({
        id,
        conclusion,
        name: "gate",
        head_sha: head,
        status: "completed",
        app: { slug: "github-actions" },
      })),
    },
  ]);
  const { check } = await owner("merge.check", {
    project_id,
    task_ids: [task.id],
  });
  return check.items.find((item) => item.name === "ci_passed")?.state;
}
if ((await gate([[7101, "failure"]])) !== "fail")
  throw new Error("The first gate receipt did not block merge");
if (
  (await gate([
    [7101, "failure"],
    [7102, "success"],
  ])) !== "pass"
)
  throw new Error("The green retry did not clear the failed gate");
await run("lead", "merge", "approve", key, "--head", head);
git(project.path, "merge", "-q", "--ff-only", head);
await run("lead", "merge", "record", key, "--commit", head);
console.log("Sandbox task passed handoff, review, both gate results and merge");

const longTitle =
  "МеждународнаяПроверкаОбновленияСчётчика CounterResetRegressionAcrossEverySupportedKeyboardLayout";
const { task: worst } = await owner("task.create", {
  project_id,
  kind: "implementation",
  title: longTitle,
  body: "Review the empty request and long title at every viewport.",
  board: {
    status: "in_progress",
    labels: [
      "accessibility-verification",
      "cross-platform-keyboard-navigation",
    ],
  },
});
for (const [index, status] of [
  "backlog",
  "todo",
  "in_progress",
  "done",
].entries()) {
  await owner("task.create", {
    project_id,
    kind: "routine",
    title: `${longTitle} ${index + 1}`,
    board: { status },
  });
}
const emptyPath = join(dirname(project.path), "empty-project");
await mkdir(emptyPath);
git(emptyPath, "init", "-qb", "main");
git(
  emptyPath,
  "-c",
  "user.name=ADE Fixture",
  "-c",
  "user.email=ade@example.invalid",
  "commit",
  "-qm",
  "Start empty project",
  "--allow-empty",
);
const { project: empty } = await owner("project.register", {
  path: emptyPath,
  key: "empty-project",
});
await owner("project.set_agent_mode", { project_id: empty.id, mode: "team" });

const companion = {
  name: "Keyboard verification team",
  key: "keyboard-verification",
  code: {
    kind: "folder",
    path: join(dirname(project.path), "keyboard-verification"),
  },
  agent_mode: "team",
  roles: Array.from({ length: 16 }, (_, index) => ({
    key: index === 15 ? "pm" : `check-${index + 1}`,
    title: `AccessibilityRegressionVerificationRole ${index + 1}`,
    client: "claude_code",
    model: "claude-opus-4-8",
    start: "later",
  })),
};
await mkdir(companion.code.path);
git(companion.code.path, "init", "-qb", "main");
git(
  companion.code.path,
  "-c",
  "user.name=ADE Fixture",
  "-c",
  "user.email=ade@example.invalid",
  "commit",
  "-qm",
  "Start keyboard project",
  "--allow-empty",
);
await save(join(companion.code.path, ".git", "display-pass-replay.json"), {
  name: "Keyboard verification",
  pace_ms: 2500,
  steps: [
    {
      kind: "prompt",
      text: "Please verify the keyboard path for resetting the counter.",
    },
    {
      kind: "reply",
      text: "Press Tab to focus Reset, then press Enter. Focus stays on Reset.",
      usage,
    },
    { kind: "limit", reset_after_secs: 3600 },
    // The StopFailure hook clears any previous idle confirmation.
    { kind: "idle" },
    ...waiting("output", "Keyboard verification ready."),
  ],
});
const { plan_hash, plan } = await owner("project.plan", { args: companion });
if (plan.problems.length)
  throw new Error(
    `The keyboard project plan was refused: ${plan.problems.map(({ pointer, code }) => `${pointer ?? "plan"} ${code}`).join(", ")}`,
  );
const companionResult = await owner("project.create", {
  args: companion,
  plan_hash,
});
const accounts = [];
for (const [index, label] of [
  "Replay main",
  "Replay reserve",
  "InternationalAccessibilityVerificationAccount",
].entries()) {
  const { account } = await owner("account.create", {
    client: "claude_code",
    label,
    kind: "subscription",
    overage: "none",
    make_default: index === 0,
  });
  await writeFile(
    join(account.home.canonical_path, ".ade-display-pass-account"),
    "",
  );
  await owner("account.check_sign_in", { account_id: account.id });
  accounts.push(account);
}
const db = new DatabaseSync(join(root, "state", "ade.sqlite3"));
// Fresh provider readings for the isolated fake accounts. The move still
// runs the product's admissibility checks, transcript carry and resume.
db.exec("PRAGMA busy_timeout = 3000");
const readAt = Date.now();
const limitReading = db.prepare(
  "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?, ?, ?) ON CONFLICT(account_id) DO UPDATE SET reading = excluded.reading, read_at = excluded.read_at",
);
for (const [index, account] of accounts.entries()) {
  limitReading.run(
    account.id,
    JSON.stringify({
      source: "claude_usage_control",
      read_at: new Date(readAt).toISOString(),
      verdict: "room",
      windows: [
        {
          name: "5h",
          used_percent: 17 + index * 14,
          window_minutes: 300,
          reached: false,
          resets_at: new Date(readAt + 3_600_000).toISOString(),
        },
      ],
    }),
    readAt,
  );
}
const dialogue = await owner("agent.start", {
  project_id: companionResult.project.id,
  role: { key: "check-1", title: companion.roles[0].title },
  client: "claude_code",
  account_id: accounts[0].id,
  cwd: { kind: "project" },
  prompt: "Please verify the keyboard path for resetting the counter.",
});
const companionTerminals = async () =>
  (await owner("terminal.list", { project_id: companionResult.project.id }))
    .terminals;
const initialDialogue = async () =>
  (await companionTerminals()).find((tab) => tab.id === dialogue.terminal.id);
const readyToMove = await until(
  "the companion role's resumable turn",
  async () => {
    const tab = await initialDialogue();
    return (
      tab?.agent?.limit?.kind === "usage_limit" &&
      tab.agent.state === "at_limit" &&
      tab.agent.session.resumable &&
      tab.agent.idle_confirmed_at &&
      tab
    );
  },
).catch(async (error) => {
  const tab = await initialDialogue();
  console.error("Companion replay state", {
    terminal: tab?.state,
    agent: tab?.agent?.state,
    limit: tab?.agent?.limit?.kind,
    resumable: tab?.agent?.session.resumable,
    idle: Boolean(tab?.agent?.idle_confirmed_at),
  });
  throw error;
});
const {
  move: { move_id },
} = await owner("account.move", {
  terminal_id: readyToMove.id,
  expect_generation: readyToMove.generation,
  to_account_id: accounts[1].id,
});
await until(
  "the manual account move",
  async () => {
    const { move } = await owner("account.move.get", { move_id });
    if (
      move.state === "failed" ||
      (move.state === "done" && move.outcome !== "moved")
    )
      throw new Error(
        `The companion role move ended as ${move.outcome ?? move.state}`,
      );
    return move.state === "done";
  },
  50_000,
);
console.log("The companion replay role resumed on the reserve account");
const remainingLimit = await owner("agent.start", {
  project_id: companionResult.project.id,
  role: { key: "check-2", title: companion.roles[1].title },
  client: "claude_code",
  account_id: accounts[2].id,
  cwd: { kind: "project" },
});
const safeApprovalName = "sandbox-sprint-verification";
const approval = spawn(
  binary,
  [
    "--ade-cli",
    "--project",
    project.key,
    "--timeout",
    "600",
    "session",
    "open",
    safeApprovalName,
    "--set",
    "lead",
  ],
  {
    env: {
      ...process.env,
      ADE_TEST_HOOK_ROOT: root,
      ADE_TEST_HOOK_INSTANCE: instance,
    },
    stdio: "ignore",
  },
);
approval.unref();
const pending = await until("pending session approval", () =>
  owner("control.approval.list").then(({ approvals }) =>
    approvals.find(
      (item) =>
        item.state === "pending" &&
        item.subject.terms.session_name === safeApprovalName,
    ),
  ),
);
await run("pm", "task", "dispatch", worst.key, "--to", "lead", "--for", "lead");
await dispatchReturnedRole(worst, "worker-1", "work");
await command("worker-1", ["crash"]);
const crashed = await until("the crashed worker", async () => {
  const entry = await role("worker-1");
  return entry.state === "ended" && entry;
});
const crashedTab = (await terminals()).find(
  (tab) => tab.id === crashed.terminal_id,
);
// The product's restore summary is created by a requested desktop shutdown.
// A replay crash does not generate it. Seed just its presentation record in
// the scratch database, using the terminal and generation that actually ended.
try {
  db.prepare(
    "UPDATE window_close SET restore_summary = ?, summary_dismissed = 0 WHERE singleton = 1",
  ).run(
    JSON.stringify([
      {
        role_id: crashed.id,
        project_id,
        terminal_id: crashedTab.id,
        generation: crashedTab.generation,
        title: crashed.title,
        client: crashed.client,
        account_label: null,
        state: "interrupted",
      },
    ]),
  );
} finally {
  db.close();
}
const { tasks: openTasks } = await owner("task.list", {
  project_id,
  state: "open",
});
const fullTeam = (await roles()).map((entry) => ({
  terminal: entry.terminal_id,
  heldKeys: openTasks
    .filter((task) => task.holder?.holder.role_id === entry.id)
    .map((task) => task.key),
}));
if (!fullTeam.some((entry) => entry.heldKeys.length > 0))
  throw new Error("The full Team fixture has no held tasks");
await mkdir(join(output, "lan"), { recursive: true });
await save(join(output, "lan", "display-pass-ready"), {
  sandbox: project.name,
  fullTeam,
  key,
  title,
  question,
  worst: { key: worst.key, title: longTitle },
  empty: empty.name,
  emptyId: empty.id,
  companion: companion.name,
  approval: pending.id,
  dialogueTerminal: dialogue.terminal.id,
  limitTerminal: remainingLimit.terminal.id,
});
