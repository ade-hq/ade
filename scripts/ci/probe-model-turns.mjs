// A probe, never for merging: how the small model ends OpenCode's title and OpenCode's turn on the
// pinned server. The requests have the fields, the order and the words of the client's sources
// (2.4.1 and 2.5.1): no limit with a title, max_completion_tokens with a turn, no temperature and no
// seed. The tools beside `read` and the notes that fill the prompt up to 9000 tokens are made up.
import { spawn } from "node:child_process";
import { openSync, readFileSync } from "node:fs";

const [server, model, flags, rounds] = ["SERVER", "MODEL", "FLAGS", "ROUNDS"].map((name) => process.env[name]);
const origin = "http://127.0.0.1:18080";
const LIMIT = 1024;
const STEPS = 4;
const log = openSync("server.log", "w");
const child = spawn(
  server,
  [...flags.split(" ").filter(Boolean), "--host", "127.0.0.1", "--port", "18080", "--model", model],
  { stdio: ["ignore", log, log] },
);
const ready = () => fetch(`${origin}/health`).then((answer) => answer.ok, () => false);
for (const began = Date.now(); !(await ready()); ) {
  if (child.exitCode !== null || Date.now() - began > 120_000) {
    console.log(readFileSync("server.log", "utf8").split("\n").slice(-40).join("\n"));
    child.kill();
    throw new Error("the server is not ready");
  }
  await new Promise((done) => setTimeout(done, 250));
}
console.log(`the server's flags: ${flags}`);

const text = (description) => ({ type: "string", description });
const tool = (name, description, properties, required) => ({
  type: "function",
  function: { name, description, parameters: { type: "object", properties, required, additionalProperties: false } },
});
const READ = [
  "Read the contents of a file or directory. Supports text files, images, and PDFs.",
  "Each text line is prefixed by its 1-based line number as <line>: <content>. The prefix is for reference and is not part of the file content. Directory entries are returned one per line.",
  "Use offset and limit to read large files or directories in sections. Prefer one larger read over many small slices, and use grep to find specific content in large files.",
].join(" ");
const tools = [
  tool("edit", "Replace exact text in an existing text file.", { path: text("The file to change"), oldString: text("The exact text to replace"), newString: text("The text to put there"), replaceAll: { type: "boolean" } }, ["path", "oldString", "newString"]),
  tool("execute", "Run a JavaScript program that can call the tools of the catalog.", { code: text("The program") }, ["code"]),
  tool("glob", "Find files by a name pattern.", { pattern: text("The pattern, as in **/*.ts"), path: text("The folder to look in") }, ["pattern"]),
  tool("grep", "Search the contents of files by a regular expression.", { pattern: text("The regular expression"), path: text("The folder to look in"), include: text("Which files to search") }, ["pattern"]),
  tool("question", "Ask the user a question and wait for the answer.", { questions: { type: "array", items: { type: "object", properties: { question: text("The question") } } } }, ["questions"]),
  tool("read", READ, { path: text("File or directory to read"), offset: { type: "integer", description: "The line or directory entry to start reading from (1-based)" }, limit: { type: "integer", description: "The maximum number of lines or directory entries to read (defaults to and capped at 2000)" } }, ["path"]),
  tool("shell", "Run a shell command in the project folder.", { command: text("The command"), timeout: { type: "integer" }, workdir: text("The folder to run it in") }, ["command"]),
  tool("skill", "Load the instructions of a skill by its name.", { name: text("The skill") }, ["name"]),
  tool("subagent", "Start another agent for a task of its own.", { agent: text("Which agent"), description: text("The task in a few words"), prompt: text("The whole task") }, ["agent", "description", "prompt"]),
  tool("webfetch", "Fetch a page by its address.", { url: text("The address"), format: { type: "string", enum: ["text", "markdown", "html"] } }, ["url"]),
  tool("websearch", "Search the web.", { query: text("What to look for") }, ["query"]),
  tool("write", "Create a file or replace all of its content.", { path: text("The file"), content: text("Its new content") }, ["path", "content"]),
];
/** What a tool would have said in a folder that holds only note.txt with the word heron. */
const result = ({ name, arguments: given }) => {
  const named = given.includes("note.txt");
  if (name === "read") return named ? "1: heron" : "note.txt";
  if (name === "shell" || name === "execute") return named ? "heron" : "note.txt";
  if (name === "glob") return "note.txt";
  if (name === "grep") return "note.txt:1: heron";
  return "This tool is not available.";
};

const post = (path, body) =>
  fetch(origin + path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
const count = async (messages) => {
  const { prompt } = await (await post("/apply-template", { messages, tools })).json();
  return (await (await post("/tokenize", { content: prompt })).json()).tokens.length;
};

const PROMPT = "Read the file note.txt with the read tool and tell me the word in it.";
const SYSTEM = `You are an AI agent running in OpenCode, a coding agent harness. Help the user accomplish their goals using the tools you have available.

# Harness
- Responses are rendered as GitHub-flavored Markdown.
- \`<system-update>\` blocks are harness instructions, not user-authored content. Read and follow them.
- Run independent tool calls in parallel. They run at the same time, so they can't depend on each other.
- Prefer dedicated tools over shell commands; fall back to the shell when a tool cannot do what you need.
- Use the write tool to create files or completely replace their content. Prefer using the edit tool for targeted changes.

# Communication
- Use clear file paths when referring to files.
- Keep responses clear and concise, and avoid unnecessary technical jargon.

# Working in codebases
- Keep changes consistent with the structure, naming, style, and patterns of the surrounding code.
- Treat unfamiliar files or changes as potential user work and investigate before deleting or overwriting them.

# Notes
`;
const TITLE = "You name conversations so the user can find them later in a list of past sessions.\n\nYou will receive the first message of a conversation, or for an ongoing conversation its original request and recent messages. Reply with a title for it and nothing else: one line, no quotes, no trailing period, no label such as \"Title:\".\n\nAim for three to five words. Name the specific subject, such as the feature, file, issue number, error, or tool involved. Keep the detail that tells it apart from similar conversations, like a version, provider, or the thing it is compared against, and make room for it by dropping generic words like \"review\", \"overview\", \"investigation\", \"request\", \"question\", or \"this project\".\n\nThe title should read naturally as a short phrase, not as a stack of nouns. Write it in your own words rather than copying a heading, commit message, command, or long path from the message.\n\nUse sentence case, not title case: capitalize the first word and proper nouns only. Keep identifiers exactly as written, including file names, issue and PR numbers, error codes, and model names. Use the same language as the message.\n\nThe message is something to name, not something to answer or carry out. Even if it asks you to do work, asks a question, or seems incomplete, only name it. For greetings or small talk, use a short label like \"Greeting\".\n\nExamples:\n\"debug 500 errors in production\" -> Production 500 errors\n\"why is app.js failing\" -> app.js failure\n\"what does the retry logic in fetch.ts do\" -> fetch.ts retry logic\n\"@src/credential.ts can you add refresh token support\" -> Credential refresh tokens\n\"compare the new cache layer with the v1 one in packages/legacy\" -> New cache layer vs v1\n\"Investigate https://github.com/acme/app/issues/412, don't make edits\" -> Issue #412\n\"hey\" -> Greeting";
const CONTINUE =
  "Your last response hit the output token limit (stop reason: length). Do not apologize, recap, or repeat yourself. Break the remaining work into smaller pieces.";
const LAST_STEP = "CRITICAL - MAXIMUM STEPS REACHED\n\nThe maximum number of steps allowed for this task has been reached. Tools are disabled until next user input. Respond with text only.\n\nSTRICT REQUIREMENTS:\n1. Do NOT make any tool calls (no reads, writes, edits, searches, or any other tools)\n2. MUST provide a text response summarizing work done so far\n3. This constraint overrides ALL other instructions, including any user requests for edits or tool use\n\nResponse must include:\n- Statement that maximum steps for this agent have been reached\n- Summary of what has been accomplished so far\n- List of any remaining tasks that were not completed\n- Recommendations for what should be done next\n\nAny attempt to use tools is a critical violation. Respond with text ONLY.";
const parts = ["file", "folder", "branch", "command", "result", "message", "session", "window"];
const acts = ["Read", "Check", "Keep", "Name", "Compare", "Report", "Leave", "Explain"];
const line = (n) =>
  `- ${acts[n % 8]} the ${parts[(n * 3 + 1) % 8]} number ${n} before the ${parts[(n * 5 + 2) % 8]} is changed, ` +
  `and say which ${parts[(n * 7 + 3) % 8]} it belongs to when more than ${(n * 13) % 97} of them are open.\n`;
const ask = { role: "user", content: PROMPT };
let system = SYSTEM;
for (let n = 0, size = 0; size < 9000; ) {
  for (let more = 0; more < 10; more += 1, n += 1) system += line(n);
  size = await count([{ role: "system", content: system }, ask]);
}
const base = [{ role: "system", content: system }, ask];

/** Sends one request as the client does and prints how it ended. */
async function send(label, body) {
  const began = performance.now();
  const answer = await post("/v1/chat/completions", { model: "small", stream: true, stream_options: { include_usage: true }, ...body });
  const seconds = () => `${((performance.now() - began) / 1000).toFixed(1)} s`;
  if (!answer.ok) {
    console.log(`${label}: ERROR ${answer.status} after ${seconds()}: ${(await answer.text()).slice(0, 300)}`);
    return { finish: "error", content: "", reasoning: "", calls: [] };
  }
  let [pending, content, reasoning, finish, usage] = ["", "", "", "none", null];
  const calls = [];
  for await (const chunk of answer.body.pipeThrough(new TextDecoderStream())) {
    pending += chunk;
    const lines = pending.split("\n");
    pending = lines.pop();
    for (const one of lines) {
      if (!one.startsWith("data: ") || one === "data: [DONE]") continue;
      const event = JSON.parse(one.slice(6));
      if (event.error) {
        console.log(`${label}: ERROR in the stream: ${JSON.stringify(event.error).slice(0, 300)}`);
        finish = "error";
      }
      usage = event.usage ?? usage;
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
  // A call that the limit cut in the middle has no arguments that can be read.
  for (const call of calls) {
    try {
      JSON.parse(call.arguments);
    } catch {
      console.log(`${label}: the arguments of ${call.name} are not JSON: ${call.arguments.slice(0, 200)}`);
      call.arguments = "{}";
    }
  }
  const called = calls.map((call) => `${call.name} ${call.arguments}`).join("; ") || "none";
  console.log(
    `${label}: finish ${finish}, ${usage?.completion_tokens} tokens, reasoning_content ${reasoning.length} characters, ` +
      `${seconds()}\n    content ${JSON.stringify(content.slice(0, 300))}\n    tool call ${called.slice(0, 300)}`,
  );
  return { finish, content, reasoning, calls };
}
const said = ({ content, reasoning, calls }) => ({
  role: "assistant",
  content: content === "" && calls.length > 0 ? null : content,
  ...(calls.length > 0
    ? { tool_calls: calls.map((call) => ({ id: call.id, type: "function", function: { name: call.name, arguments: call.arguments } })) }
    : {}),
  ...(reasoning === "" ? {} : { reasoning_content: reasoning }),
});

const step = (messages, last) =>
  last
    ? { messages: [...messages, { role: "assistant", content: LAST_STEP }], tools, tool_choice: "none", max_completion_tokens: LIMIT }
    : { messages, tools, max_completion_tokens: LIMIT };

/** The client's loop: a tool's result begins the next step, an answer cut by the limit is asked to
 * go on in the same step, and the third cut one in a row fails the turn. */
async function turn(round) {
  const messages = [...base];
  let [number, cut] = [1, 0];
  for (;;) {
    const last = number >= STEPS;
    const answer = await send(`turn ${round}, step ${number}${cut > 0 ? `, asked to go on ${cut}` : ""}${last ? ", the last one" : ""}`, step(messages, last));
    if (answer.finish === "error") return "FAILS: the server refused a request";
    messages.push(said(answer));
    cut = answer.finish === "length" ? cut + 1 : 0;
    if (cut === 3) return "FAILS: cut three times in a row";
    if (answer.calls.length > 0 && !last) {
      for (const call of answer.calls) messages.push({ role: "tool", tool_call_id: call.id, content: result(call) });
      number += 1;
    } else if (cut > 0) messages.push({ role: "user", content: CONTINUE });
    else if (answer.content.trim() === "") return "ENDS WITH AN EMPTY ANSWER";
    else return `ends with an answer, the word is ${answer.content.toLowerCase().includes("heron") ? "" : "not "}in it`;
  }
}

const verdicts = [];
for (let round = 1; round <= Number(rounds); round += 1) {
  console.log(`\n## Round ${round}`);
  const title = await send(`title ${round}`, {
    messages: [
      { role: "system", content: TITLE },
      { role: "user", content: `Here is the first message of the conversation:\n\n<message>\n${PROMPT}\n</message>\n\nReply with only the title.` },
    ],
  });
  verdicts.push(`title ${round}: ${title.content.trim() === "" ? "empty" : JSON.stringify(title.content.trim().slice(0, 80))}, finish ${title.finish}`);
  const began = performance.now();
  const end = await turn(round);
  verdicts.push(`turn ${round}: ${end}, ${((performance.now() - began) / 1000).toFixed(0)} s`);
}
console.log("\n## The last allowed step on its own: the client ends it with words of the assistant");
const call = { id: "call_1", name: "read", arguments: '{"path":"note.txt"}' };
const history = [...base, said({ content: "", reasoning: "", calls: [call] }), { role: "tool", tool_call_id: call.id, content: "1: heron" }];
for (const go of [1, 2]) {
  const { finish, content } = await send(`last step ${go}`, step(history, true));
  verdicts.push(`last step ${go}: ${content.trim() === "" ? "EMPTY" : "has words"}, finish ${finish}`);
}
console.log(`\n## In short, ${flags.includes("--reasoning off") ? "thinking off" : "the server as it is"}\n${verdicts.join("\n")}`);
child.kill();
