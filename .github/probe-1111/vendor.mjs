import { randomUUID } from "node:crypto";

export const model = "claude-sonnet-4-6";
export const reason = "The spending limit has no room for another helper right now.";

export function requestShape(body) {
  const messages = body.messages ?? [];
  const userText = messages.filter(({ role }) => role === "user").flatMap(({ content }) =>
    typeof content === "string" ? [content] : content
      .filter(({ type }) => type === "text").map(({ text }) => text));
  const last = userText.at(-1) ?? "";
  const tools = new Set((body.tools ?? []).map(({ name }) => name));
  const latest = messages.at(-1)?.content;
  return {
    child: /^ADE1111_CHILD_([a-z]+)$/u.exec(last)?.[1] ??
      (/\bADE1111_CHILD_fork\b/u.test(last) ? "fork" : undefined),
    idle: last.startsWith("ADE1111_IDLE"),
    main: userText.some((text) => text.startsWith("ADE1111_MAIN")),
    toolResult: Array.isArray(latest) && latest.some(({ type }) => type === "tool_result"),
    refusedToolIds: Array.isArray(latest) ? latest.filter((block) =>
      block.type === "tool_result" && block.is_error === true).map((block) => block.tool_use_id) : [],
    titlePrompt: /session title|title for (?:this|the) (?:coding )?(?:session|conversation)/iu.test(
      JSON.stringify([body.system, messages])),
    receivedReason: Array.isArray(latest) && latest.some((block) =>
      block.type === "tool_result" && JSON.stringify(block.content).includes(reason)),
    tools,
    bytes: Buffer.byteLength(JSON.stringify(messages)),
  };
}

export function tool(name, input) {
  return { type: "tool_use", id: `toolu_${randomUUID().replaceAll("-", "")}`, name, input };
}

export function helper(name, marker, background = false) {
  return tool(name, {
    description: `Fixture helper ${marker}`, prompt: `ADE1111_CHILD_${marker}`,
    subagent_type: "general-purpose", ...(background ? { run_in_background: true } : {}),
  });
}

export function inputEstimate(request) {
  return Math.ceil(Buffer.byteLength(JSON.stringify(request.messages ?? [])) / 4);
}

export function answer(response, request, blocks, stress = false) {
  const stop_reason = blocks.some(({ type }) => type === "tool_use") ? "tool_use" : "end_turn";
  const delta = { stop_reason, stop_sequence: null };
  // Synthetic counts let the client run. The measured input is wire bytes.
  const usage = { input_tokens: stress ? inputEstimate(request) : 1, output_tokens: 1 };
  const message = {
    id: `msg_${randomUUID()}`, type: "message", role: "assistant", model: request.model,
    stop_reason: null, stop_sequence: null, content: [], usage,
  };
  if (request.stream !== true) {
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({ ...message, ...delta, content: blocks }));
    return;
  }
  const events = [{ type: "message_start", message }];
  for (const [index, block] of blocks.entries()) {
    const call = block.type === "tool_use";
    events.push({
      type: "content_block_start", index,
      content_block: call ? { ...block, input: {} } : { ...block, text: "" },
    }, {
      type: "content_block_delta", index, delta: call
        ? { type: "input_json_delta", partial_json: JSON.stringify(block.input) }
        : { type: "text_delta", text: block.text },
    }, { type: "content_block_stop", index });
  }
  events.push({ type: "message_delta", usage, delta }, { type: "message_stop" });
  response.writeHead(200, { "content-type": "text/event-stream" });
  response.end(events.map((event) =>
    `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(""));
}
