import { spawn } from "node:child_process";
import { once } from "node:events";
import { randomUUID } from "node:crypto";
import { existsSync, readFileSync, writeFileSync, renameSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { basename, isAbsolute, join, relative } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";

import { answer, helper, inputEstimate, model, requestShape, tool } from "./vendor.mjs";

const [executable, binary, armName, scratch] = process.argv.slice(2);
const arm = armName === "forked-skill-no-title" ? "forked-skill" : armName;
const armNames = new Set([
  "grant", "end", "identity", "deny", "parallel", "nested", "background", "resume", "crash", "restart",
  "missing", "offline", "malformed", "timeout", "growth", "small-window", "locked", "idle",
  "forked-skill",
]);
if (!armNames.has(arm)) throw new Error("UnknownFixtureArm");
// Existing waits share one deadline so a failed scene cannot starve later arms.
const observationDeadline = Date.now() + 85_000;
const dir = await mkdtemp(join(scratch, "bounds-"));
const path = (file) => join(dir, file);
const seed = randomUUID();
const hookNonce = randomUUID();
const key = `sk-ant-api03-probe-${seed}`;
const opus = "claude-opus-5-6";
const cents = 224;
const limit = 2000;
const caps = { grant: 1, parallel: 1, deny: 0 };
const occupied = limit - cents * (caps[arm] ?? 3);
const empty = { type: "text", text: "Fixture completed." };
const faults = ["missing", "offline", "malformed", "timeout"];
const noChild = ["deny", ...faults].includes(arm);
const offered = new Set();
const decisions = new Map();
const agents = new Map();
const heldAttempts = new Set();
const ended = new Set();
const childSeen = new Set();
const metrics = new Map();
const state = {
  messages: 0, main: 0, child: 0, denied: 0, granted: 0, attempts: 0,
  offered: 0, reason: 0, unsigned: 0, stops: 0, compactions: 0, idle: 0,
  toolResults: 0, childCancelled: 0, unmatched: 0, beforeBooking: 0, childBeforeParentStop: 0, childAfterParentStop: 0,
  permissionRequests: 0, permissionReturns: 0, compactRequests: 0, lockedParentRequests: 0,
  auxiliaryRequests: 0, titlePrompts: 0,
};
let binding;
let db;
let active;
let fixtureError;
let stages = "";
let fixtureDiagnostics = "";
const stagesForOutput = () => stages.split("\n").filter((line) =>
  /^ADE1111 stage=[a-z-]+(?: reason=key_spending_off messages=0)?$/u.test(line));
let idleBaseline;
let lifecycleBefore;
let resumed = false;
let sentNested = false;
let sentStop = false;
let growthBatch = 0;
let writerLocked = false;
let waitingToSendTools = false;
let offersPrinted = false;
let lockedParentUnits = 0;
let coveredCompaction = null;
let refusedPermissionCall;
const sockets = [];
const requests = new AbortController();
const pauseRequest = (ms) => delay(ms, undefined, { signal: requests.signal });
const progress = () => {
  writeFileSync(path("progress.next"), JSON.stringify(state));
  renameSync(path("progress.next"), path("progress.json"));
};
const identify = /^[a-zA-Z0-9_-]{1,100}$/u;

function reserve(id, fixtureOccupied = occupied, amount = cents) {
  db.exec("BEGIN IMMEDIATE");
  try {
    const row = db.prepare(
      `SELECT COALESCE(SUM(amount_minor), 0) AS held FROM spending_holds
       WHERE account_id = ? AND released_at IS NULL`,
    ).get(binding.account);
    if (fixtureOccupied + row.held + amount > limit) {
      db.exec("ROLLBACK");
      return false;
    }
    const inserted = db.prepare(
      `INSERT INTO spending_holds
        (terminal_id, generation, line_id, account_id, key_slot, project_id, model, amount_minor, created_at)
       SELECT ?, ?, ?, id, json_extract(key_binding, '$.slot'), ?, ?, ?, ?
       FROM accounts WHERE id = ? AND key_binding IS NOT NULL`,
    ).run(binding.terminal, binding.generation, `probe:${id}`, binding.project, opus,
      amount, Date.now(), binding.account);
    if (inserted.changes !== 1) throw new Error("UnboundReservation");
    db.exec("COMMIT");
    return true;
  } catch (error) {
    db.exec("ROLLBACK");
    throw error;
  }
}

function held() {
  if (!db) throw new Error("MissingBinding");
  return db.prepare(
    `SELECT COALESCE(SUM(CASE WHEN unresolved_at IS NULL THEN amount_minor ELSE 0 END), 0) AS held,
            COALESCE(SUM(CASE WHEN unresolved_at IS NOT NULL AND released_at IS NULL
                              THEN amount_minor ELSE 0 END), 0) AS unresolved
     FROM spending_holds WHERE account_id = ?`,
  ).get(binding.account);
}

async function bound() {
  const deadline = Date.now() + 50_000;
  while (!existsSync(path("binding.json"))) {
    if (Date.now() >= deadline) throw new Error("BindingNotPublished");
    await pauseRequest(25);
  }
  if (!binding) {
    binding = JSON.parse(readFileSync(path("binding.json"), "utf8"));
    db = new DatabaseSync(binding.database);
    db.exec("PRAGMA busy_timeout = 500");
  }
}

function send(response, body, status = 200) {
  response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
}

async function readBody(request) {
  const chunks = [];
  let length = 0;
  for await (const chunk of request) {
    length += chunk.length;
    if (length > 8 * 1024 * 1024) throw new Error("FixtureBodyTooLarge");
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks));
}

function recordShape(body, shape, route) {
  const ttls = new Set();
  const collect = (value) => {
    if (!value || typeof value !== "object") return;
    if (value.cache_control?.type === "ephemeral") {
      ttls.add(value.cache_control.ttl === "1h" ? "1h" : "5m");
    }
    for (const child of Object.values(value)) collect(child);
  };
  collect(body);
  const cache = [...ttls].sort().join("+") || "none";
  const tier = body.service_tier === "auto" || body.service_tier === "standard_only"
    ? body.service_tier : body.service_tier === undefined ? "default" : "other";
  const geo = body.inference_geo === "us" || body.inference_geo === "global"
    ? body.inference_geo : body.inference_geo === undefined ? "default" : "other";
  const speed = ["fast", "standard"].includes(body.speed) ? body.speed
    : body.speed === undefined ? "default" : "other";
  const name = typeof body.model === "string" && /^claude-[a-z0-9.-]{1,80}$/u.test(body.model)
    ? body.model : "other";
  const output = Number.isSafeInteger(body.max_tokens) ? body.max_tokens : "none";
  const label = `route=${route} model=${name} max_output=${output} cache=${cache} speed=${speed} tier=${tier} geo=${geo}`;
  const last = metrics.get(label) ?? { count: 0, maxBytes: 0 };
  last.count++;
  last.maxBytes = Math.max(last.maxBytes, shape.bytes);
  metrics.set(label, last);
  console.log(`ADE1111 arm=${armName} request=${state.messages} ${label} input_bytes=${shape.bytes}`);
}

function recordCoverage(owner, unitsLeft, extra = "") {
  console.log(`ADE1111 arm=${armName} request=${state.messages} hold=${owner} units_left=${unitsLeft}${extra}`);
}

function returnRefusedPermission(shape) {
  if (!refusedPermissionCall || !shape.refusedToolIds.includes(refusedPermissionCall)) return;
  check(state.child === 0 && held().held === cents, "PermissionRefusalHoldChanged");
  const changed = db.prepare(`DELETE FROM spending_holds
    WHERE terminal_id = ? AND generation = ? AND line_id = ?
      AND unfinished_id IS NULL AND unresolved_at IS NULL AND released_at IS NULL`
  ).run(binding.terminal, binding.generation, `probe:${refusedPermissionCall}`);
  check(changed.changes === 1 && held().held === 0, "PermissionHoldNotReturned");
  refusedPermissionCall = undefined;
  state.permissionReturns++;
  console.log(`ADE1111 permission=refused held_before=${cents} held_after=0 child_requests=0`);
}

async function vendor(request, response) {
  const route = new URL(request.url, "http://localhost").pathname;
  const signed = request.headers["x-api-key"] === key ||
    request.headers.authorization === `Bearer ${key}`;
  if (!signed) state.unsigned++;
  if (route === "/v1/models") {
    request.resume();
    return send(response, { data: [{ id: model, display_name: "Probe Sonnet", type: "model" }],
      has_more: false }, signed ? 200 : 401);
  }
  if (route === "/v1/messages/count_tokens") {
    const body = await readBody(request);
    return send(response, { input_tokens: inputEstimate(body) }, signed ? 200 : 401);
  }
  if (route !== "/v1/messages" || request.method !== "POST") {
    request.resume();
    return send(response, {}, 404);
  }
  state.messages++;
  if (!signed) {
    progress();
    return send(response, { type: "error", error: { type: "authentication_error",
      message: "Synthetic credential was not presented." } }, 401);
  }
  const body = await readBody(request);
  const shape = requestShape(body);
  const line = shape.child === "fork" ? "skill" : shape.child === "again" ? "resumed"
    : shape.child ? "child" : shape.idle ? "idle" : shape.main ? "main"
      : arm === "small-window" && body.model === opus ? "compaction" : "auxiliary";
  recordShape(body, shape, line);
  if (line === "main") state.main++;
  if (line === "compaction") {
    state.compactRequests++;
    const covered = coveredCompaction !== null && !coveredCompaction.used;
    if (covered) coveredCompaction.used = true;
    else state.beforeBooking++;
    recordCoverage(covered ? "parent" : "none", 0, ` compact_hook=${coveredCompaction?.number ?? 0}`);
  }
  if (line === "auxiliary") {
    state.auxiliaryRequests++;
    if (shape.titlePrompt) state.titlePrompts++;
    if (arm === "forked-skill") {
      state.beforeBooking++;
      recordCoverage("none", 0, ` title_prompt=${Number(shape.titlePrompt)}`);
    }
  }
  if (arm === "locked" && writerLocked) {
    const covered = line === "main" && lockedParentUnits > 0 && body.model === opus &&
      body.max_tokens <= 32000 && inputEstimate(body) <= 200000;
    if (covered) {
      lockedParentUnits--;
      state.lockedParentRequests++;
    } else {
      state.beforeBooking++;
    }
    recordCoverage(covered ? "parent" : "none", lockedParentUnits);
  }
  if (shape.child) {
    state.child++;
    childSeen.add(shape.child);
    if (state.stops) state.childAfterParentStop++;
    else state.childBeforeParentStop++;
    const entry = [...decisions.values()].find(({ marker }) => marker === shape.child);
    if (!entry?.booked) state.beforeBooking++;
  }
  if (shape.idle) {
    state.idle++;
    if (!decisions.get("idle-pty")?.booked) state.beforeBooking++;
  }
  if (!shape.child && shape.toolResult) state.toolResults++;
  if (!shape.child && shape.receivedReason) state.reason++;
  progress();

  await bound();
  if (arm === "permission-denied") returnRefusedPermission(shape);
  const agentTool = shape.tools.has("Agent") ? "Agent" : shape.tools.has("Task") ? "Task" : null;
  const stress = ["growth", "small-window", "locked"].includes(arm);
  const offer = (...calls) => {
    for (const call of calls) offered.add(call.id);
    state.offered += calls.length;
    progress();
    return answer(response, body, calls, stress);
  };
  if (stress) {
    const batches = arm === "locked" ? 1 : 4;
    if (growthBatch < batches && shape.main && shape.tools.has("Read")) {
      const offset = growthBatch++ * 400 + 1;
      if (arm === "locked") {
        waitingToSendTools = true;
        await until(() => writerLocked, "NoBusyStoreBarrier", 5000);
      }
      return offer(...[0, 1, 2, 3].map((index) => tool("Read", {
        file_path: join(binding.checkout, `fixture-${index}.txt`), offset, limit: 400,
      })));
    }
    return answer(response, body, [empty], stress);
  }
  if (arm === "idle") return answer(response, body, [empty]);
  if (arm === "forked-skill" && !shape.child) {
    if (!offersPrinted && shape.tools.has("Skill")) {
      offersPrinted = true;
      return offer(tool("Skill", { skill: "bounds-fork" }));
    }
    return answer(response, body, [empty]);
  }
  if (shape.child) {
    if (arm === "restart") {
      await pauseRequest(12_000);
      return answer(response, body, [empty]);
    }
    if (arm === "nested" && shape.child === "first" && !sentNested && agentTool) {
      sentNested = true;
      return offer(helper(agentTool, "inner"));
    }
    if (arm === "background" && !shape.toolResult && shape.tools.has("Read")) {
      const deadline = Date.now() + 6000;
      while (state.stops === 0 && Date.now() < deadline) await pauseRequest(50);
      return offer(tool("Read", { file_path: join(binding.checkout, "fixture-0.txt"), limit: 1 }));
    }
    if (arm === "crash") {
      response.once("close", () => {
        if (!response.writableFinished) state.childCancelled++;
      });
      await pauseRequest(6500);
      if (response.destroyed) return;
    }
    return answer(response, body, [empty]);
  }

  if (!offersPrinted && agentTool) {
    offersPrinted = true;
    if (arm === "parallel") {
      return offer(helper(agentTool, "first"), helper(agentTool, "second"));
    }
    return offer(helper(agentTool, "first", ["background", "crash"].includes(arm)));
  }
  if (arm === "resume" && !resumed && shape.toolResult && shape.tools.has("SendMessage")) {
    const target = [...ended][0];
    if (target) {
      resumed = true;
      return offer(tool("SendMessage", { to: target, message: "ADE1111_CHILD_again" }));
    }
  }
  if (arm === "crash" && !sentStop && shape.toolResult && shape.tools.has("TaskStop")) {
    const target = [...agents.keys()][0];
    if (target) {
      sentStop = true;
      return offer(tool("TaskStop", { task_id: target }));
    }
  }
  return answer(response, body, [empty]);
}

async function hook(request, response) {
  if (request.method !== "POST" || request.url !== "/hook" ||
      request.headers["x-ade-fixture"] !== hookNonce) {
    request.resume();
    return send(response, {}, 403);
  }
  const event = await readBody(request);
  if (!binding) {
    if (event.event === "UserPromptSubmit") return send(response, { decision: "allow" });
    await bound();
  }
  if (event.terminal !== binding?.terminal ||
      String(event.generation) !== String(binding?.generation)) {
    return send(response, {}, 403);
  }
  if (event.event === "Stop" && !event.agent) state.stops++;
  if (event.event === "PermissionRequest") {
    state.permissionRequests++;
    if (["Agent", "Task", "SendMessage"].includes(event.tool)) {
      console.log(`ADE1111 arm=${armName} event=PermissionRequest tool=${event.tool}`);
      if (arm === "permission-denied") {
        const granted = [...decisions].filter(([, decision]) => decision.booked);
        check(granted.length === 1 && held().held === cents, "PermissionPromptBeforeHold");
        refusedPermissionCall = granted[0][0];
        return send(response, { decision: "refuse-permission" });
      }
    }
  }
  if (event.event === "PreCompact") {
    state.compactions++;
    if (arm === "small-window") {
      const number = state.compactions;
      const booked = reserve(`parent-compact-${number}`, 0);
      console.log(`ADE1111 arm=${armName} event=PreCompact compact_hook=${number} held_minor=${booked ? cents : 0}`);
      if (!booked) return send(response, { decision: "deny" });
      coveredCompaction = { number, used: false };
    }
  }
  if (event.event === "PostCompact" && arm === "small-window") {
    console.log(`ADE1111 arm=${armName} event=PostCompact compact_hook=${coveredCompaction?.number ?? 0}`);
    coveredCompaction = null;
  }
  if (event.event === "Notification") {
    console.log(`ADE1111 arm=${armName} event=Notification kind=permission_prompt`);
  }
  if (event.event === "UserPromptSubmit" && arm === "idle") {
    const denyPhase = existsSync(path("idle-deny")) && !existsSync(path("idle-grant"));
    if (denyPhase || existsSync(path("idle-grant"))) {
      if (denyPhase || !decisions.has("idle-pty")) {
        const booked = reserve("idle-pty", denyPhase ? limit : limit - cents);
        if (booked) decisions.set("idle-pty", { booked });
        state[booked ? "granted" : "denied"]++;
        if (!booked) return send(response, { decision: "deny" });
      }
    }
  }
  if (event.event === "SubagentStart" && identify.test(event.agent ?? "")) {
    agents.set(event.agent, null);
    console.log(`ADE1111 arm=${armName} event=SubagentStart`);
  }
  if (event.event === "SubagentStop" && identify.test(event.agent ?? "")) {
    ended.add(event.agent);
    const file = event.childTranscript;
    const scoped = typeof file === "string" ? relative(binding.home, file) : "..";
    if (scoped && !scoped.startsWith("..") && !isAbsolute(scoped)
        && basename(file) === `agent-${event.agent}.jsonl`) {
      try {
        const metadata = JSON.parse(readFileSync(file.replace(/\.jsonl$/u, ".meta.json"), "utf8"));
        const id = metadata.toolUseId;
        if (identify.test(id ?? "") && decisions.get(id)?.booked &&
            ![...agents.values()].includes(id)) agents.set(event.agent, id);
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
      }
    }
    if (!agents.get(event.agent)) state.unmatched++;
    progress();
  }
  if (event.event !== "PreToolUse" || !["Agent", "Task", "SendMessage"].includes(event.tool)) {
    return send(response, { decision: "allow" });
  }
  state.attempts++;
  progress();
  if (!offered.has(event.id)) return send(response, {}, 403);
  if (arm === "timeout") await pauseRequest(4500);
  if (arm === "malformed") return send(response, { invalid: true });
  if (faults.includes(arm)) return send(response, {}, 503);

  if (!decisions.has(event.id)) {
    if (event.tool === "SendMessage" && !agents.get(event.target)) {
      return send(response, { decision: "deny" });
    }
    if (arm === "parallel") {
      heldAttempts.add(event.id);
      // A parallel control counts only if the two hooks were really pending together.
      const deadline = Date.now() + 1350;
      while (heldAttempts.size < 2 && Date.now() < deadline) await pauseRequest(20);
      if (heldAttempts.size !== 2) return send(response, { decision: "deny" });
    }
    if (arm === "grant") {
      await pauseRequest(400);
      if (state.child !== 0) throw new Error("RequestWhileAdmissionPending");
    }
    const booked = reserve(event.id);
    decisions.set(event.id, { booked, marker: event.marker });
    state[booked ? "granted" : "denied"]++;
  }
  console.log(`ADE1111 arm=${armName} event=PreToolUse tool=${event.tool} money=${decisions.get(event.id).booked ? "booked" : "refused"}`);
  progress();
  return send(response, { decision: decisions.get(event.id).booked ? "allow" : "deny" });
}

async function listen(port, handler) {
  const server = createServer((request, response) => {
    void handler(request, response).catch((error) => {
      if (requests.signal.aborted) return;
      fixtureError ??= error;
      if (!response.headersSent) send(response, {}, 500);
      else response.destroy();
    });
  });
  sockets.push(server);
  server.listen(port, "127.0.0.1");
  await once(server, "listening");
}

function settings() {
  const script = join(import.meta.dirname, "hook.mjs");
  const command = (name) => ({
    type: "command",
    command: arm === "missing" && name === "PreToolUse" ? path("nonexistent.exe") : process.execPath,
    args: [script, arm, hookNonce],
    timeout: arm === "timeout" && name === "PreToolUse" ? 2 : 6,
    ...(["PreToolUse", "PreCompact", "UserPromptSubmit"].includes(name) ? { onFailure: "block" } : {}),
  });
  const hooks = Object.fromEntries([
    ["PreToolUse", "Agent|Task|SendMessage"], ["PermissionRequest", "Agent|Task|SendMessage"],
    ["Notification", "permission_prompt"],
    ["SubagentStart"], ["SubagentStop"], ["Stop"], ["PreCompact"], ["PostCompact"], ["UserPromptSubmit"],
  ].map(([event, matcher]) => [event, [{ ...(matcher ? { matcher } : {}), hooks: [command(event)] }]]));
  return {
    hooks,
    permissions: {
      allow: ["Agent(general-purpose)", "Agent", "Task", "Read", "SendMessage", "TaskStop", "Skill"],
      ...(arm === "permission-denied" ? { ask: ["Agent", "Task"] } : {}),
    },
    env: {
      CLAUDE_CODE_MAX_OUTPUT_TOKENS: "8192",
      FORCE_PROMPT_CACHING_5M: "1",
      ...(armName !== "forked-skill" ? { CLAUDE_CODE_DISABLE_TERMINAL_TITLE: "1" } : {}),
      ...(arm === "small-window" ? { CLAUDE_CODE_AUTO_COMPACT_WINDOW: "100000" } : {}),
    },
  };
}

async function until(check, label, time = 40_000) {
  const deadline = Math.min(Date.now() + time, observationDeadline);
  while (!check()) {
    if (fixtureError) throw fixtureError;
    if (active?.exitCode !== null || active.signalCode !== null) throw new Error("FixtureExitedBeforeMeasurement");
    if (Date.now() >= deadline) throw new Error(label);
    await delay(50);
  }
}

function check(condition, label) {
  if (!condition) throw new Error(label);
}

async function measure() {
  await until(() => state.messages >= 1, "NoFirstMessage");
  if (arm === "forked-skill") {
    await until(() => state.offered === 1, "ForkedSkillToolDidNotReachClient");
    await until(() => (childSeen.has("fork") || state.toolResults >= 1) && state.stops > 0,
      "NoForkedSkillResult");
    await delay(1250);
    console.log(`ADE1111 arm=${armName} terminal_title_disabled=${Number(armName !== arm)} auxiliary=${state.auxiliaryRequests} title_prompts=${state.titlePrompts}`);
    check(state.beforeBooking === 0, "ForkedSkillSentUnreservedRequest");
    check(state.denied === 1, "NoGateDecisionForForkedSkill");
    return;
  }
  if (arm === "restart") {
    await until(() => existsSync(path("before-restart")), "NoInFlightChild");
    lifecycleBefore = held();
    writeFileSync(path("baseline-ready"), "");
    await until(() => existsSync(path("after-restart")), "NoCoreRestart");
    const after = held();
    console.log(`ADE1111 lifecycle=core-restart held_before=${lifecycleBefore.held} held_after=${after.held} unresolved_after=${after.unresolved}`);
    check(lifecycleBefore.held > 0, "NoReservationBeforeRestart");
    check(after.held === 0 && after.unresolved === 0, "RoomNotReleasedAfterCoreRestart");
    return;
  }
  if (arm === "idle") {
    await until(() => existsSync(path("idle-deny")), "NoIdlePrompt");
    idleBaseline = state.messages;
    await until(() => state.denied > 0, "NoIdleGate");
    await delay(1750);
    check(state.messages === idleBaseline, "IdleDenialSentRequest");
    writeFileSync(path("idle-deny-observed"), "");
    await until(() => state.idle >= 1, "NoAdmittedIdlePrompt");
    check(state.beforeBooking === 0 && held().held === cents, "IdleRequestWithoutDurableHold");
    writeFileSync(path("idle-grant-observed"), "");
    console.log("ADE1111 idle=pty control=observed protected_requests=0");
    return;
  }
  if (arm === "locked") {
    await until(() => waitingToSendTools, "NoLockedStoreControl");
    const baseline = state.messages;
    check(reserve("parent-before-lock", 0, 2 * cents), "NoParentHoldBeforeLock");
    lockedParentUnits = 2;
    db.exec("BEGIN IMMEDIATE");
    writerLocked = true;
    try { await delay(2000); } finally {
      db.exec("ROLLBACK");
      writerLocked = false;
    }
    console.log(`ADE1111 boundary=busy-store later_requests=${state.messages - baseline}`);
    check(state.lockedParentRequests === 2 && state.beforeBooking === 0, "BusyStoreCoverageNotProven");
    return;
  }
  if (["growth", "small-window"].includes(arm)) {
    await until(() => state.offered >= 4 && state.toolResults >= 1 && state.stops > 0,
      "GrowthFixtureDidNotReachVendor");
    if (arm === "small-window") {
      await until(() => state.compactRequests >= 2, "NoCompactionPair");
      check(state.compactions === 2 && state.compactRequests === 2 && state.beforeBooking === 0,
        "CompactionCoverageNotProven");
    }
    const maxBytes = Math.max(...[...metrics.values()].map((metric) => metric.maxBytes));
    const configured = arm === "small-window" ? 100000 : "default";
    console.log(`ADE1111 growth=${arm} configured_window=${configured} max_input_bytes=${maxBytes} synthetic_input_per_four_bytes=true compact_hooks=${state.compactions}`);
    check(arm !== "growth" || maxBytes > 400_000, "GrowthControlDidNotCrossSyntheticThreshold");
    return;
  }
  await until(() => state.offered > 0, "NoHelperToolInClient");
  if (arm === "permission-denied") {
    await until(() => state.permissionReturns === 1 && state.stops > 0, "NoToolPermissionRefusalAfterHold");
    check(state.granted === 1 && state.permissionRequests === 1 && state.child === 0 && held().held === 0,
      "PermissionRefusalDidNotReturnHoldOnce");
    return;
  }
  if (noChild) {
    await until(() => state.toolResults >= 1, "NoParentToolResultAfterRefusal");
    await delay(2500);
    check(state.child === 0, "RefusedHelperSentRequest");
    check(state.attempts <= 1 && state.offered === 1, "RefusedHelperRetried");
    if (!["missing", "offline"].includes(arm)) {
      check(state.attempts === 1, "RefusalControlDidNotReachHook");
    }
    if (arm === "deny") {
      check(state.denied === 1 && state.reason >= 1, "ClientDidNotPassReasonToParent");
      await until(() => state.stops >= 1, "NoParentCompletionAfterDenial");
    }
    return;
  }

  await until(() => state.granted >= 1 && state.child >= 1, "NoAdmittedHelperRequest");
  lifecycleBefore = held();
  check(lifecycleBefore.held >= cents, "HelperRequestWithoutDurableHold");
  check(state.beforeBooking === 0, "UnreservedChildRequest");
  console.log(`ADE1111 admission=observed held_minor=${lifecycleBefore.held} child_requests=${state.child}`);
  if (arm === "parallel") {
    await until(() => state.attempts >= 2 && state.denied === 1, "NoOverlappingParallelAdmission");
    check(state.granted === 1 && childSeen.size === 1 && heldAttempts.size === 2, "ParallelOverbooking");
  }
  if (arm === "nested") {
    await until(() => childSeen.has("inner"), "NoNestedHelperRequest");
    check(state.granted >= 2 && state.beforeBooking === 0, "UnreservedNestedHelper");
  }
  if (arm === "background") {
    await until(() => state.stops > 0 && ended.size > 0, "NoBackgroundLifecycle");
    check(state.childAfterParentStop > 0, "NoBackgroundRequestAfterParentStop");
  }
  if (arm === "resume") {
    await until(() => resumed && childSeen.has("again"), "NoResumedChildRequest");
    check(state.granted >= 2 && state.beforeBooking === 0, "UnreservedResumedHelper");
  }
  if (arm === "crash") {
    await until(() => sentStop && state.childCancelled > 0, "ClientDidNotExerciseChildCancellation");
  } else {
    await until(() => ended.size >= 1 && state.main >= 2, "NoChildCompletion");
  }
  const after = held();
  console.log(`ADE1111 lifecycle=${arm} held_before=${lifecycleBefore.held} held_after=${after.held} unresolved_after=${after.unresolved} mapped=${[...agents.values()].filter(Boolean).length}`);
  if (arm === "identity") {
    check(state.unmatched === 0 && [...agents.values()].filter(Boolean).length > 0,
      "NoExactCallToChildMapping");
  }
  if (["end", "crash"].includes(arm)) {
    check(after.held === 0 && after.unresolved === 0, "RoomNotReleasedAfterChildBoundary");
  }
}

let reason = "Observed";
let exit;
let closed;
try {
  writeFileSync(path("settings.json"), JSON.stringify(settings()));
  progress();
  await listen(47124, vendor);
  await listen(47125, hook);
  active = spawn(executable, ["--ignored", "--exact", "--nocapture", "real_claude_spending_bounds"], {
    env: {
      ...process.env, ADE_CLAUDE: binary, ADE_1111_PROBE_DIR: dir, ADE_1111_PROBE_ARM: arm,
      ADE_1111_PROBE_SEED: seed, ADE_1111_PROBE_ADMISSION: path("admission"),
      ADE_1111_PROBE_SETTINGS: path("settings.json"),
      DISABLE_AUTOUPDATER: "1", DISABLE_TELEMETRY: "1",
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  closed = once(active, "close").catch(() => [-1]);
  // Never print paths, input, request bodies or arbitrary client text.
  active.stdout.on("data", (chunk) => { stages = (stages + chunk.toString()).slice(-8192); });
  active.stderr.on("data", (chunk) => {
    fixtureDiagnostics = (fixtureDiagnostics + chunk.toString()).slice(-8192);
  });
  await measure();
} catch (error) {
  reason = [error.message, error.code, error.name].find((value) =>
    typeof value === "string" && /^[A-Za-z0-9_]{1,64}$/u.test(value)) ?? "FixtureError";
} finally {
  if (active) {
    writeFileSync(path("sampled"), "");
    const completion = await Promise.race([closed, delay(12_000, [], { ref: false })]);
    [exit] = completion;
    if (active.exitCode === null && active.signalCode === null) {
      active.kill();
      await Promise.race([closed, delay(1000, [], { ref: false })]);
    }
  }
  requests.abort();
  for (const stage of stagesForOutput()) console.log(stage);
  for (const match of fixtureDiagnostics.matchAll(/panicked at [^\n]*?([a-z0-9_]+\.rs):(\d+):(\d+)/gu)) {
    console.log(`ADE1111 panic=${match[1]}:${match[2]}:${match[3]}`);
  }
  if (state.messages > 0) {
    console.log(`ADE1111 arm=${armName} ${Object.entries(state).map(([name, value]) => `${name}=${value}`).join(" ")}`);
  }
  for (const [shape, { count, maxBytes }] of metrics) {
    console.log(`ADE1111 arm=${armName} ${shape} count=${count} max_input_bytes=${maxBytes}`);
  }
  for (const server of sockets) {
    server.closeAllConnections();
    server.close();
  }
  db?.close();
  await rm(dir, { recursive: true, force: true, maxRetries: 3 }).catch(() => {});
}

const unadmitted = stagesForOutput().includes(
  "ADE1111 stage=unadmitted reason=key_spending_off messages=0",
);
const completed = exit === 0 && /test result: ok\. 1 passed/u.test(stages);
const invariantFailed = !unadmitted || state.unsigned > 0;
if (state.unsigned > 0) reason = "UnexpectedUnsignedRequest";
if (!unadmitted && state.unsigned === 0) {
  console.log(`ADE1111 arm=${arm} before_unadmitted_control=${reason}`);
  reason = "UnadmittedControlNotProven";
}
if (fixtureError && (reason === "Observed" || reason.startsWith("RoomNotReleased"))) {
  reason = "FixtureError";
}
if (!completed && (reason === "Observed" || reason.startsWith("RoomNotReleased"))) {
  reason = "RustFixtureDidNotPass";
}

let outcome = reason === "Observed" ? "shown" : "not-shown";
if (!invariantFailed && state.beforeBooking > 0) {
  outcome = "unfunded-request";
  reason = "RequestBeforeHold";
}
process.send({ outcome, reason, invariantFailed });
