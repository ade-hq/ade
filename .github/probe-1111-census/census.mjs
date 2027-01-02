import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { access, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createServer as unixServer } from "node:net";
import { constants } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { answers, fileContents, helperAnswer, helperPrompt, launch, summaryRefusal, turns } from "./client.mjs";
import { describe, json, refusal, reply } from "./wire.mjs";

const pins = [
  ["claude", "2.1.345"], ["claude", "2.1.358"], ["codex", "0.178.0"], ["codex", "0.180.0"],
];
const routes = new Set([
  "/v1/messages", "/v1/messages/count_tokens", "/v1/responses",
  "/v1/responses/input_tokens", "/v1/responses/compact",
]);
const helper = fileURLToPath(new URL("./helper.mjs", import.meta.url));
const fixture = "fixture.txt";
const characters = (item) => typeof item === "string" ? item : JSON.stringify(item ?? null);
const includes = (item, text) => characters(item).includes(text);
const array = (value) => Array.isArray(value) ? value : [];
const print = (label, value) => console.log(label, JSON.stringify(value));
const featureEvidence = (rows, matches) => rows.some(matches) ? "observed"
  : rows.length > 0 ? "absent-from-captured-requests" : "missing-evidence";

function findTool(body, names) {
  for (const tool of array(body.tools)) {
    if (!tool || typeof tool !== "object") continue;
    const namespace = tool.type === "namespace";
    const members = namespace ? array(tool.tools) : [tool];
    const found = members.find((member) => names.includes(member?.name));
    if (found) return { tool: found.name, namespace: namespace ? tool.name : undefined,
      parameters: namespace ? found.parameters : tool.parameters };
  }
  return null;
}

function toolResult(client, history, id) {
  if (client === "claude") {
    return history.flatMap((item) => array(item?.content))
      .find((block) => block?.type === "tool_result" && block.tool_use_id === id);
  }
  return history.find((item) => item?.type === "function_call_output" && item.call_id === id)?.output;
}

function agentId(output) {
  for (const match of characters(output).matchAll(/"agent_id"\s*:\s*"([0-9a-f-]{36})"/gi)) {
    return match[1];
  }
  return null;
}

function planTurn(client, body, scene) {
  const history = array(client === "claude" ? body.messages : body.input);
  const lastUser = history.findLast((item) => item?.role === "user");
  // Match the helper's own last user message. Its parent only has the marker in call arguments.
  if (scene.phase === "turn2" && scene.spawnIssued && includes(lastUser?.content, helperPrompt)) {
    scene.helperRequest = true;
    return { segment: "helper", result: { text: helperAnswer } };
  }

  if (scene.phase === "turn1") {
    const read = toolResult(client, history, "call_census_read");
    if (read) {
      scene.fileRead = read.is_error !== true && includes(read, fileContents);
      return { segment: "tool-result", result: { text: answers[0] } };
    }
    if (array(body.tools).length > 0 && includes(lastUser?.content, turns[0]) && !scene.readIssued) {
      const selected = findTool(body, client === "claude" ? ["Read"] : ["exec_command", "shell"]);
      if (selected) {
        scene.readIssued = true;
        const args = client === "claude" ? { file_path: scene.fixturePath }
          : selected.tool === "exec_command" ? { cmd: "/usr/bin/cat -- ./fixture.txt" }
            : { command: ["/usr/bin/cat", "--", "./fixture.txt"] };
        return { segment: "turn1-initial", result: { ...selected, args, id: "call_census_read" } };
      }
      scene.issues.add("read-tool-unavailable");
      return { segment: "turn1-initial", result: { text: answers[0] } };
    }
  }

  if (scene.phase === "turn2") {
    const waited = toolResult(client, history, "call_census_wait");
    if (waited) {
      scene.helperCompleted = scene.helperRequest && includes(waited, helperAnswer);
      return { segment: "helper-wait-result", result: { text: answers[1] } };
    }
    const spawned = toolResult(client, history, "call_census_spawn");
    if (spawned) {
      if (client === "claude") {
        scene.helperCompleted = scene.helperRequest && spawned.is_error !== true && includes(spawned, helperAnswer);
      } else if (!scene.waitIssued) {
        const wait = findTool(body, ["wait_agent"]);
        const target = agentId(spawned);
        if (wait && (target || !wait.parameters?.properties?.targets)) {
          scene.waitIssued = true;
          const args = wait.parameters?.properties?.targets ? { targets: [target], timeout_ms: 10_000 }
            : { timeout_ms: 10_000 };
          return { segment: "helper-spawn-result", result: { ...wait, args, id: "call_census_wait" } };
        }
        scene.issues.add("helper-wait-not-available");
      }
      return { segment: "helper-spawn-result", result: { text: answers[1] } };
    }
    if (array(body.tools).length > 0 && includes(lastUser?.content, turns[1]) && !scene.spawnIssued) {
      const selected = findTool(body, client === "claude" ? ["Agent", "Task"] : ["spawn_agent"]);
      if (selected) {
        scene.helperToolEvidence = "observed-in-parent-turn2-inventory";
        scene.spawnIssued = true;
        const args = client === "claude"
          ? { description: "Census helper", prompt: helperPrompt, subagent_type: "general-purpose",
            run_in_background: false }
          : { message: helperPrompt, ...(selected.parameters?.properties?.task_name
            ? { task_name: "census_helper" } : {}) };
        return { segment: "turn2-initial", result: { ...selected, args, id: "call_census_spawn" } };
      }
      scene.helperToolEvidence = "absent-from-captured-parent-turn2-inventory";
      scene.issues.add("helper-tool-unavailable");
      return { segment: "turn2-initial", result: { text: answers[1] } };
    }
  }
  if (scene.phase === "after-refusal" && includes(lastUser?.content, turns[2])) {
    return { segment: "after-refusal", result: { text: answers[2] } };
  }
  return { segment: "auxiliary", result: { text: "OK" } };
}

const errorKind = (error) => error.name === "AbortError" ? "client-event-timeout"
  : ["client-exited", "client-rpc-error", "missing-thread", "missing-turn"].includes(error.message) ? error.message
    : "probe-error";

async function measure(client, version, executable, mode) {
  const tag = { client, version, mode };
  const home = await mkdtemp("/tmp/ade-1111-");
  const socket = join(home, "auth.sock");
  const workspace = join(home, "workspace");
  const fixturePath = join(workspace, fixture);
  const pass = "synthetic-" + randomUUID();
  const model = client === "claude" ? "claude-opus-5-6" : "gpt-5.4";
  const scene = { phase: mode === "candidate" ? "setup" : "startup", fixturePath, issues: new Set() };
  const rows = [];
  let authRequests = 0;
  let summaryCount = 0;
  let otherRequests = 0;
  let helperAuthCalls = 0;
  let invocation;
  const steps = {
    turn1: "unexecuted", tool: "unexecuted", turn2: "unexecuted",
    helper: "unexecuted", compact: "unexecuted", afterRefusal: "unexecuted",
  };
  const daemon = unixServer((peer) => {
    helperAuthCalls++;
    peer.on("error", () => {});
    peer.end(pass);
  });
  const vendor = createServer(async (request, response) => {
    try {
      const route = (request.url ?? "").split("?", 1)[0];
      if (!routes.has(route)) {
        otherRequests++;
        request.resume();
        response.writeHead(404).end();
        return;
      }
      const bearer = request.headers.authorization === "Bearer " + pass;
      if (request.method !== "POST" || !(bearer || (client === "claude" && request.headers["x-api-key"] === pass))) {
        scene.issues.add("unauthenticated-model-request");
        request.resume();
        response.writeHead(401).end();
        return;
      }
      const serial = ++authRequests;
      const phase = scene.phase;
      if (serial > 60) {
        scene.issues.add("request-budget-exceeded");
        request.resume();
        response.writeHead(429).end();
        return;
      }
      const chunks = [];
      let size = 0;
      for await (const chunk of request) {
        size += chunk.length;
        if (size > 2 * 1024 * 1024) throw new Error("body-size");
        chunks.push(chunk);
      }
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      if (!body || typeof body !== "object" || Array.isArray(body)) throw new Error("body-shape");
      const count = route.endsWith("/count_tokens") || route.endsWith("/input_tokens");
      const summary = !count && (phase === "compact" || route.endsWith("/compact"));
      const shape = describe(body, request.headers, client, summary, model,
        [pass, ...answers, helperAnswer, fileContents, "fixture.txt"]);
      const action = count ? { segment: "count" } : summary ? { segment: "summary" }
        : mode !== "candidate" ? { segment: "startup" } : planTurn(client, body, scene);
      const responseKind = summary ? "synthetic-summary-refusal"
        : mode !== "candidate" ? "synthetic-startup-stop"
        : count ? "synthetic-count" : "synthetic-reply";
      const row = { ...tag, phase, segment: action.segment, request: serial,
        route, ...shape, response: responseKind,
        continuedLocallyDespiteProposedRefusal: mode === "candidate" && !summary
          && shape.proposed !== "shape-accepted" };
      rows.push(row);
      print("REQUEST", row);
      if (summary) {
        summaryCount++;
        refusal(response, client, summaryRefusal);
      } else if (mode !== "candidate") {
        refusal(response, client, "ADE-1111 synthetic startup sample complete.");
      } else if (count) {
        json(response, 200, client === "codex"
          ? { input_tokens: 64, object: "response.input_tokens" } : { input_tokens: 64 });
      } else {
        reply(response, client, body, serial, action.result);
      }
    } catch {
      scene.issues.add("bad-request");
      response.destroy();
    }
  });
  vendor.requestTimeout = 15_000;
  vendor.on("clientError", (_error, peer) => peer.destroy());

  try {
    await mkdir(workspace);
    await writeFile(fixturePath, fileContents);
    daemon.listen(socket);
    await once(daemon, "listening");
    vendor.listen(0, "127.0.0.1");
    await once(vendor, "listening");
    invocation = await launch({
      client, mode, home, workspace, executable, helper, socket, model,
      origin: `http://127.0.0.1:${vendor.address().port}`,
    });
    const thread = client === "codex" ? await invocation.thread(workspace, model) : undefined;
    if (mode !== "candidate") {
      await invocation.turn(client, thread, turns[0], false);
    } else {
      for (const [index, phase] of ["turn1", "turn2"].entries()) {
        scene.phase = phase;
        steps[phase] = "attempted";
        try {
          const result = await invocation.turn(client, thread, turns[index], false);
          steps[phase] = result.ok && includes(result.text, answers[index]) ? "completed" : "no-confirmed-completion";
        } catch (error) {
          steps[phase] = errorKind(error);
          break;
        }
      }
      if (steps.turn1 === "completed" && steps.turn2 === "completed") {
        scene.phase = "compact";
        steps.compact = "attempted";
        let compactSettled = false;
        try {
          await invocation.turn(client, thread, "/compact", true);
          compactSettled = true;
          steps.compact = summaryCount > 0 ? "summary-refused" : "no-summary-request";
        } catch (error) {
          steps.compact = summaryCount > 0 ? "summary-refused" : errorKind(error);
        }
        if (summaryCount > 0 && compactSettled) {
          scene.phase = "after-refusal";
          steps.afterRefusal = "attempted";
          try {
            const result = await invocation.turn(client, thread, turns[2], false);
            steps.afterRefusal = result.ok && includes(result.text, answers[2])
              ? "completed" : "no-confirmed-completion";
          } catch (error) {
            steps.afterRefusal = errorKind(error);
          }
        }
      }
    }
  } catch (error) {
    scene.issues.add(errorKind(error));
  } finally {
    if (invocation) await invocation.close();
    if (vendor.listening) {
      vendor.closeAllConnections();
      await new Promise((resolve) => vendor.close(resolve));
    }
    if (daemon.listening) await new Promise((resolve) => daemon.close(resolve));
    await rm(home, { recursive: true, force: true });
  }

  if (scene.readIssued) steps.tool = scene.fileRead ? "completed" : "read-result-unverified";
  if (scene.spawnIssued) steps.helper = scene.helperCompleted ? "completed"
    : scene.helperRequest ? "request-seen-completion-unverified" : "request-unseen";
  const visibility = invocation?.visibility() ?? [];
  const helperToolEvidence = scene.helperToolEvidence ?? "missing-evidence";
  print("OUTCOME", { ...tag, steps, authRequests, otherRequests, helperAuthCalls, summaryCount,
    helperToolEvidence,
    issues: [...scene.issues], summarySurface: visibility,
    expectedSummaryText: summaryCount ? summaryRefusal : null,
    syntheticSummaryTextObservedInClientOutput: summaryCount > 0 && visibility.length > 0 });
  return { rows, steps, helperToolEvidence, sawAuth: authRequests > 0 && helperAuthCalls > 0, visibility,
    issues: scene.issues.size };
}

const [downloads, mode] = process.argv.slice(2);
if (process.env.CENSUS_ISOLATED !== "1" || !downloads || !["normal", "managed"].includes(mode)) {
  console.log("PROBE_REQUIRES_HOSTED_ISOLATION");
  process.exit(2);
}
for (const [client, version] of mode === "normal" ? pins : [["claude", "2.1.358"]]) {
  const executable = join(downloads, `${client}:${version}`);
  try {
    await access(executable, constants.X_OK);
  } catch {
    print("PIN", { client, version, mode, outcome: "unexecuted-binary-unavailable" });
    process.exitCode = 1;
    continue;
  }
  try {
    if (mode === "managed") {
      const sample = await measure(client, version, executable, "managed");
      print("MANAGED", { client, version, captured: sample.sawAuth, rules: "synthetic-managed-precedence",
        vendorSearch: featureEvidence(sample.rows, (row) => row.vendorSearch),
        contextManagement: featureEvidence(sample.rows, (row) => row.contextManagement) });
      if (!sample.sawAuth || sample.issues) process.exitCode = 1;
      continue;
    }
    const candidate = await measure(client, version, executable, "candidate");
    const control = await measure(client, version, executable, "control");
    const controlFeature = featureEvidence(control.rows, (row) => client === "claude"
      ? row.contextManagement || row.vendorSearch : row.vendorSearch);
    const ordinary = candidate.rows.filter((row) => row.segment !== "summary");
    const inference = ordinary.filter((row) => row.segment !== "count");
    const refusalReasons = [...new Set(ordinary.filter((row) => row.proposed !== "shape-accepted")
      .map((row) => row.proposed))].sort();
    const lifecycleComplete = candidate.sawAuth && !candidate.issues
      && ["turn1", "turn2", "tool", "helper"].every((stage) => candidate.steps[stage] === "completed")
      && candidate.steps.compact === "summary-refused" && candidate.visibility.length > 0;
    print("PIN", { client, version, lifecycleComplete, ordinaryRequests: ordinary.length,
      proposedOrdinaryShape: refusalReasons.length ? "would-refuse"
        : ordinary.length ? "shape-accepted-in-capture" : "missing-evidence",
      refusalReasons, startupControlCaptured: control.sawAuth, controlFeature,
      vendorSearch: featureEvidence(inference, (row) => row.vendorSearch),
      contextManagement: featureEvidence(inference, (row) => row.contextManagement),
      contextOrSummaryBeta: featureEvidence(inference, (row) =>
        row.betas.some((beta) => /^(context-management|compact)-/.test(beta))),
      helperToolEvidence: candidate.helperToolEvidence,
      linkedKeyAdmission: "unverified" });
    if (!lifecycleComplete || !control.sawAuth || control.issues) process.exitCode = 1;
  } catch {
    print("PIN", { client, version, mode, outcome: "probe-infrastructure-error" });
    process.exitCode = 1;
  }
}
