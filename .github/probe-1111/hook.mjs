const reason = "The spending limit has no room for another helper right now.";
let event;
const [arm, nonce] = process.argv.slice(2);
try {
  const chunks = [];
  let length = 0;
  for await (const chunk of process.stdin) {
    length += chunk.length;
    if (length > 1024 * 1024) throw new Error("HookInputTooLarge");
    chunks.push(chunk);
  }
  const input = JSON.parse(Buffer.concat(chunks));
  event = input.hook_event_name;
  const port = event === "PreToolUse" && arm === "offline" ? 47126 : 47125;
  const reply = await fetch(`http://127.0.0.1:${port}/hook`, {
    method: "POST",
    headers: { "x-ade-fixture": nonce },
    signal: AbortSignal.timeout(arm === "timeout" ? 9000 : 2000),
    body: JSON.stringify({
      event,
      terminal: process.env.ADE_TERMINAL_ID,
      generation: process.env.ADE_GENERATION,
      caller: input.agent_id,
      id: input.tool_use_id,
      tool: input.tool_name,
      transcript: input.transcript_path,
      marker: /^ADE1111_CHILD_([a-z]+)$/u.exec(input.tool_input?.prompt)?.[1],
      target: input.tool_name === "SendMessage" ? input.tool_input.to : undefined,
      agent: input.agent_id,
      childTranscript: input.agent_transcript_path,
    }),
  });
  if (!reply.ok) throw new Error("HookReplyFailed");
  const result = await reply.json();
  if (result.decision === "allow") {
    console.log("{}");
  } else if (result.decision === "refuse-permission" && event === "PermissionRequest") {
    console.log(JSON.stringify({ hookSpecificOutput: {
      hookEventName: event, decision: { behavior: "deny", message: "Fixture operator refused this tool." },
    } }));
  } else if (result.decision === "deny" && event === "PreToolUse") {
    console.log(JSON.stringify({ hookSpecificOutput: {
      hookEventName: event, permissionDecision: "deny", permissionDecisionReason: reason,
    } }));
  } else if (result.decision === "deny" && ["PreCompact", "UserPromptSubmit"].includes(event)) {
    console.log(JSON.stringify({ decision: "block", reason }));
  } else {
    throw new Error("InvalidHookReply");
  }
} catch {
  // The synchronous hook fails closed. The client also has onFailure: block
  // for failures that prevent this script from running at all.
  console.error(reason);
  process.exitCode = ["PreToolUse", "PreCompact", "UserPromptSubmit"].includes(event) ? 2 : 1;
}
