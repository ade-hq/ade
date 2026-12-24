// A probe, never for merging: how fast a hosted runner reads and writes with the pinned model
// server and the small model, asked as OpenCode asks: 12 tools, about 9000 tokens, streamed.
import { spawn } from "node:child_process";
import { openSync, readFileSync } from "node:fs";

const [server, model] = [process.env.SERVER, process.env.MODEL];
const origin = "http://127.0.0.1:18080";
const log = openSync("server.log", "w");
const child = spawn(
  server,
  ["--host", "127.0.0.1", "--port", "18080", "--alias", "small", "--ctx-size", "32768"]
    .concat(["--parallel", "1", "--no-webui", "--device", "none", "--metrics", "--offline"])
    .concat(["--model", model]),
  { stdio: ["ignore", log, log] },
);
const since = (start) => ((performance.now() - start) / 1000).toFixed(1);
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const fail = (text) => {
  console.log(readFileSync("server.log", "utf8").split("\n").slice(-40).join("\n"));
  child.kill();
  throw new Error(text);
};

const started = performance.now();
for (;;) {
  const ready = await fetch(`${origin}/health`).then((r) => r.ok, () => false);
  if (ready) break;
  if (child.exitCode !== null) fail(`the server ended with ${child.exitCode}`);
  if (performance.now() - started > 300_000) fail("the server is not ready after 300 s");
  await wait(250);
}
console.log(`server ready after ${since(started)} s`);

const text = (description) => ({ type: "string", description });
const tool = (name, description, properties, required) => ({
  type: "function",
  function: { name, description, parameters: { type: "object", properties, required, additionalProperties: false } },
});
const tools = [
  tool("edit", "Replace exact text in an existing text file.", { path: text("The file to change"), oldString: text("The exact text to replace"), newString: text("The text to put there"), replaceAll: { type: "boolean" } }, ["path", "oldString", "newString"]),
  tool("execute", "Run a JavaScript program that can call the tools of the catalog.", { code: text("The program") }, ["code"]),
  tool("glob", "Find files by a name pattern.", { pattern: text("The pattern, as in **/*.ts"), path: text("The folder to look in") }, ["pattern"]),
  tool("grep", "Search the contents of files by a regular expression.", { pattern: text("The regular expression"), path: text("The folder to look in"), include: text("Which files to search") }, ["pattern"]),
  tool("question", "Ask the user a question and wait for the answer.", { questions: { type: "array", items: { type: "object", properties: { question: text("The question") } } } }, ["questions"]),
  tool("read", "Read a file or list a folder.", { path: text("The file or folder to read"), offset: { type: "integer" }, limit: { type: "integer" } }, ["path"]),
  tool("shell", "Run a shell command in the project folder.", { command: text("The command"), timeout: { type: "integer" }, workdir: text("The folder to run it in") }, ["command"]),
  tool("skill", "Load the instructions of a skill by its name.", { name: text("The skill") }, ["name"]),
  tool("subagent", "Start another agent for a task of its own.", { agent: text("Which agent"), description: text("The task in a few words"), prompt: text("The whole task") }, ["agent", "description", "prompt"]),
  tool("webfetch", "Fetch a page by its address.", { url: text("The address"), format: { type: "string", enum: ["text", "markdown", "html"] } }, ["url"]),
  tool("websearch", "Search the web.", { query: text("What to look for") }, ["query"]),
  tool("write", "Create a file or replace all of its content.", { path: text("The file"), content: text("Its new content") }, ["path", "content"]),
];
const names = tools.map((one) => one.function.name);

const post = (path, body) =>
  fetch(origin + path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
const count = async (messages) => {
  const { prompt } = await (await post("/apply-template", { messages, tools })).json();
  return (await (await post("/tokenize", { content: prompt })).json()).tokens.length;
};
const intro =
  "You are an AI agent running in a coding tool. Help the user with the tools you have. " +
  "Use the read tool to look at files. Keep answers short.\n\n# Notes about the harness\n";
const parts = ["file", "folder", "branch", "command", "result", "message", "session", "window"];
const acts = ["Read", "Check", "Keep", "Name", "Compare", "Report", "Leave", "Explain"];
const line = (n) =>
  `- ${acts[n % 8]} the ${parts[(n * 3 + 1) % 8]} number ${n} before the ${parts[(n * 5 + 2) % 8]} is changed, ` +
  `and say which ${parts[(n * 7 + 3) % 8]} it belongs to when more than ${(n * 13) % 97} of them are open.\n`;
const ask = { role: "user", content: "Read the file note.txt with the read tool and tell me the word in it." };
let system = intro;
let size = 0;
for (let n = 0; size < 9000; ) {
  for (let more = 0; more < 10; more += 1, n += 1) system += line(n);
  size = await count([{ role: "system", content: system }, ask]);
}
console.log(`the made-up prompt has ${size} tokens, ${tools.length} tools`);

async function turn(label, messages, more = {}) {
  const start = performance.now();
  const body = { model: "small", stream: true, stream_options: { include_usage: true }, max_tokens: 1024, messages, ...more };
  const response = await post("/v1/chat/completions", body);
  const headers = since(start);
  if (!response.ok) fail(`${label}: ${response.status} ${await response.text()}`);
  let [pending, content, reasoning, finish, usage, timings] = ["", "", "", "", null, null];
  const calls = [];
  for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
    pending += chunk;
    const lines = pending.split("\n");
    pending = lines.pop();
    for (const one of lines) {
      if (!one.startsWith("data: ") || one === "data: [DONE]") continue;
      const event = JSON.parse(one.slice(6));
      usage = event.usage ?? usage;
      timings = event.timings ?? timings;
      const choice = event.choices?.[0];
      finish = choice?.finish_reason ?? finish;
      content += choice?.delta?.content ?? "";
      reasoning += choice?.delta?.reasoning_content ?? "";
      for (const call of choice?.delta?.tool_calls ?? []) {
        calls[call.index] ??= { id: call.id, name: "", arguments: "" };
        calls[call.index].name += call.function?.name ?? "";
        calls[call.index].arguments += call.function?.arguments ?? "";
      }
    }
  }
  const formed = calls.map((call) => {
    try {
      const given = JSON.parse(call.arguments);
      return names.includes(call.name) && typeof given === "object" && given !== null;
    } catch {
      return false;
    }
  });
  console.log(`\n## ${label}`);
  console.log(`headers after ${headers} s, the end after ${since(start)} s, finish ${finish}`);
  console.log(`usage ${JSON.stringify(usage)}`);
  console.log(`timings ${JSON.stringify(timings)}`);
  console.log(`content ${JSON.stringify(content)}`);
  if (reasoning) console.log(`reasoning ${JSON.stringify(reasoning.slice(0, 400))}`);
  console.log(`tool calls ${JSON.stringify(calls)}, well-formed: ${JSON.stringify(formed)}`);
  return { content, calls };
}

const base = [{ role: "system", content: system }];
const title = [
  { role: "system", content: "You name conversations. Reply with a short title only." },
  { role: "user", content: `Here is the first message:\n\n${ask.content}\n\nReply with only the title.` },
];
// OpenCode asks for the conversation's title beside the first request.
const first = turn("first request, cold, with tools", [...base, ask], { tools });
await wait(300);
const named = turn("the title, asked beside it", title);
const { calls, content } = await first;
await named;
const call = calls[0] ?? { id: "made-up", name: "read", arguments: '{"path":"note.txt"}' };
const answered = [
  ...base,
  ask,
  { role: "assistant", content, tool_calls: [{ id: call.id, type: "function", function: { name: call.name, arguments: call.arguments } }] },
  { role: "tool", tool_call_id: call.id, content: "1: heron\n" },
];
await turn("second request, after the tool's result", answered, { tools });
for (const seed of [2, 3])
  await turn(`the first request again, seed ${seed}`, [...base, ask], { tools, seed });
await turn("a question that needs no tool", [...base, { role: "user", content: "Say hello in one short sentence." }], { tools });
console.log(`\n${await (await fetch(`${origin}/metrics`)).text()}`.split("\n").filter((one) => /^llamacpp:(prompt|tokens)/.test(one)).join("\n"));
child.kill();
