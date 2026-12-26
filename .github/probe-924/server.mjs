// The stand-in for both vendors on loopback. It answers with fixed words, asks for a tool when the
// scenario says so, and writes down what each request carried. No request leaves the machine.
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import { KEY, OTHER } from "./shared.mjs";

export const seen = [];
export const plan = { refuse: 0, tool: null, turns: 1, usage: null, look: false };

const who = (headers) => {
  const shown = [headers["x-api-key"], headers.authorization?.replace(/^Bearer /, "")].filter(Boolean);
  if (!shown.length) return "none";
  return [...new Set(shown.map((one) => (one === KEY ? "helper" : one === OTHER ? "other" : "unknown")))].join("+");
};
const name = (one) => (one === undefined ? "none" : one.includes(KEY) ? "helper" : one.includes(OTHER) ? "other" : "unknown");
/** How many tool results came after the person's latest words, and those results' text. */
const after = (items, isResult) => {
  const words = items.findLastIndex((item) => item.role === "user" && JSON.stringify(item).includes("PARENT") && !isResult(item));
  const results = words < 0 ? [] : items.slice(words + 1).filter(isResult);
  return { spoken: words >= 0, done: results.length, text: JSON.stringify(results) };
};

/** Which running programs hold the key in their arguments or variables. Names only. */
function holders() {
  try {
    if (process.platform === "win32") {
      const rows = execFileSync("powershell", ["-NoProfile", "-Command", "Get-CimInstance Win32_Process | Select-Object Name,CommandLine | ConvertTo-Json -Compress"], { encoding: "utf8", maxBuffer: 1 << 26 });
      return { arguments: JSON.parse(rows).filter((row) => row.CommandLine?.includes(KEY)).map((row) => row.Name), variables: "not read on Windows" };
    }
    if (process.platform === "darwin") {
      const rows = execFileSync("ps", ["-axww", "-o", "args="], { encoding: "utf8", maxBuffer: 1 << 26 }).split("\n");
      if (!rows.some((row) => row.includes("run.mjs"))) throw new Error("ps did not show this script's own arguments");
      return { arguments: rows.filter((row) => row.includes(KEY)).map((row) => row.split(" ")[0]), variables: "not read on macOS" };
    }
    const found = { arguments: [], variables: [] };
    for (const pid of readdirSync("/proc").filter((name) => /^\d+$/.test(name)))
      for (const [part, list] of [["cmdline", found.arguments], ["environ", found.variables]])
        try {
          if (readFileSync(`/proc/${pid}/${part}`, "latin1").includes(KEY)) list.push(readFileSync(`/proc/${pid}/comm`, "utf8").trim());
        } catch {}
    return found;
  } catch (error) {
    return { error: String(error).slice(0, 200) };
  }
}

const events = (list) => list.map((event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join("");
const send = (response, status, type, body) => {
  response.writeHead(status, { "content-type": type, connection: "close" });
  response.end(body);
};

function anthropic(request, asked, response, note) {
  const names = (asked.tools ?? []).map((tool) => tool.name ?? tool.type);
  const all = JSON.stringify(asked.messages ?? []);
  const { spoken, done, text } = after(asked.messages ?? [], (message) => JSON.stringify(message.content ?? "").includes('"type":"tool_result"'));
  Object.assign(note, {
    model: asked.model, max_tokens: asked.max_tokens, tools: names, beta: request.headers["anthropic-beta"],
    cache: [...new Set([...JSON.stringify(asked).matchAll(/"cache_control":(\{[^}]*\})/g)].map((one) => one[1]))],
    speed: asked.speed, helper: all.includes("HELPER-TASK") && !all.includes("PARENT"),
    results: [...text.matchAll(/LOOK ran[^"\\]*|NO-ROOM[^"\\]*/g)].map((one) => one[0]), keyInside: all.includes(KEY),
    done, output: text.slice(0, 600), roles: (asked.messages ?? []).map((message) => message.role).slice(-6),
  });
  const wants = plan.tool && names.length > 3 && !note.helper && spoken && done < plan.turns;
  const calls = wants ? plan.tool(names, done) : [];
  note.asked = calls.map((call) => call.name);
  const usage = plan.usage ?? { input_tokens: 1000, output_tokens: 10, cache_creation_input_tokens: 0, cache_read_input_tokens: 0 };
  const blocks = calls.length ? calls.map((call, index) => ({ type: "tool_use", id: `toolu_${seen.length}_${index}`, name: call.name, input: call.input })) : [{ type: "text", text: "STAND-IN ANSWER" }];
  const end = calls.length ? "tool_use" : "end_turn";
  const message = { id: `msg_${seen.length}`, type: "message", role: "assistant", model: asked.model, stop_reason: null, stop_sequence: null, content: [], usage };
  if (!asked.stream) return send(response, 200, "application/json", JSON.stringify({ ...message, stop_reason: end, content: blocks }));
  send(response, 200, "text/event-stream", events([
    { type: "message_start", message },
    ...blocks.flatMap((block, index) => [
      { type: "content_block_start", index, content_block: block.type === "text" ? { type: "text", text: "" } : { ...block, input: {} } },
      { type: "content_block_delta", index, delta: block.type === "text" ? { type: "text_delta", text: block.text } : { type: "input_json_delta", partial_json: JSON.stringify(block.input) } },
      { type: "content_block_stop", index },
    ]),
    { type: "message_delta", delta: { stop_reason: end, stop_sequence: null }, usage },
    { type: "message_stop" },
  ]));
}

function openai(request, asked, response, note) {
  const given = asked.input ?? [];
  // Some models get their tools as an item of the talk, not in the field.
  // There the ordinary tools sit inside a namespace called "functions" and are called by plain name.
  const tools = [...(asked.tools ?? []), ...given.filter((item) => item.type === "additional_tools").flatMap((item) => item.tools ?? [])].flatMap((tool) => (tool.type === "namespace" && tool.name === "functions" ? tool.tools : [tool]));
  const all = JSON.stringify(given);
  const { spoken, done, text } = after(given, (item) => /_output$/.test(item.type ?? ""));
  const turn = JSON.parse(asked.client_metadata?.["x-codex-turn-metadata"] ?? "{}");
  const { input, tools: _tools, instructions, ...rest } = asked;
  Object.assign(note, {
    model: asked.model, tools: tools.map((tool) => `${tool.type}:${tool.name ?? ""}`), fields: rest,
    thread: Object.fromEntries(Object.entries(request.headers).filter(([name]) => /thread|session|subagent|parent|window/.test(name))),
    helper: Boolean(request.headers["x-openai-subagent"] || request.headers["x-codex-parent-thread-id"] || (turn.agent_name && turn.agent_name !== "/root")),
    agent: turn.agent_name, items: given.map((item) => item.type ?? item.role), done,
    results: [...text.matchAll(/LOOK ran[^"\\]*/g)].map((one) => one[0]), keyInside: all.includes(KEY),
    output: text.slice(0, 900),
  });
  const wants = plan.tool && !note.helper && spoken && done < plan.turns;
  const calls = wants ? plan.tool(tools, done) : [];
  note.asked = calls.map((call) => call.name);
  const items = calls.length
    ? calls.map((call, index) => ({ call_id: `call_${seen.length}_${index}`, id: `item_${seen.length}_${index}`, ...call }))
    : [{ type: "message", role: "assistant", id: `m${seen.length}`, content: [{ type: "output_text", text: "STAND-IN ANSWER" }] }];
  const id = `resp_${seen.length}`;
  send(response, 200, "text/event-stream", events([
    { type: "response.created", response: { id } },
    ...items.map((item) => ({ type: "response.output_item.done", item })),
    { type: "response.completed", response: { id, usage: { input_tokens: 1000, output_tokens: 10, total_tokens: 1010, input_tokens_details: null, output_tokens_details: null } } },
  ]));
}

export const server = createServer((request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", () => {
    const path = request.url.split("?")[0];
    const note = { n: seen.length + 1, at: Date.now(), request: `${request.method} ${path}`, key: who(request.headers), carriers: { "x-api-key": name(request.headers["x-api-key"]), authorization: name(request.headers.authorization) }, encoding: request.headers["content-encoding"] };
    seen.push(note);
    let asked = {};
    try {
      asked = JSON.parse(Buffer.concat(parts).toString("utf8") || "{}");
    } catch {
      note.unreadable = true;
    }
    const model = /\/(messages|responses)$/.test(path) && request.method === "POST";
    if (model && plan.look) {
      plan.look = false;
      note.holders = holders();
    }
    if (model && plan.refuse > 0) {
      plan.refuse -= 1;
      note.refused = true;
      return send(response, 401, "application/json", JSON.stringify({ type: "error", error: { type: "authentication_error", code: "invalid_api_key", message: "invalid key" } }));
    }
    if (path.endsWith("/messages")) return anthropic(request, asked, response, note);
    if (path.endsWith("/responses") && model) return openai(request, asked, response, note);
    if (path.endsWith("/count_tokens")) return send(response, 200, "application/json", '{"input_tokens":10}');
    if (path.endsWith("/v1/models")) return send(response, 200, "application/json", JSON.stringify({ object: "list", data: [{ id: "gpt-6.2-sol", object: "model", created: 1, owned_by: "system" }] }));
    send(response, 404, "application/json", '{"type":"error","error":{"type":"not_found_error","message":"not here"}}');
  });
});
