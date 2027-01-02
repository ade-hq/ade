const common = "model tools tool_choice stream metadata service_tier";
const fields = {
  claude: new Set((common + " messages system thinking output_config max_tokens stop_sequences temperature top_p top_k inference_geo cache_control").split(" ")),
  codex: new Set((common + " input instructions parallel_tool_calls reasoning text truncation personality max_output_tokens include store background temperature prompt_cache_key prompt_cache_options prompt_cache_retention safety_identifier").split(" ")),
};
const namespaceFields = new Set(["type", "name", "description", "tools"]);
const metadataProbeOnlyLimitBytes = 16 * 1024;
const type = (value) => value === null ? "null" : Array.isArray(value) ? "array" : typeof value;
const object = (value) => type(value) === "object";
const kind = (tool) => tool?.type ?? "implicit";
const localCodexTool = (tool) => object(tool)
  && ["function", "custom"].includes(kind(tool))
  && typeof tool.name === "string"
  && (tool.defer_loading == null || tool.defer_loading === false);
const localNamespace = (tool) => typeof tool.name === "string"
  && tool.name.length > 0
  && typeof tool.description === "string"
  && Object.keys(tool).every((key) => namespaceFields.has(key))
  && Array.isArray(tool.tools)
  && tool.tools.length > 0
  && tool.tools.every(localCodexTool);

// A shape comparison against request.rs at 5ff66fad9 and the two proposed changes.
// No tokenizer, hold, opaque replay validator or actual upstream lives in this probe.
export function describe(body, headers, client, summary, model, forbiddenNames) {
  // Emit protocol identifiers only. Known fixture strings and paths never enter this projection.
  const name = (value) => (
    typeof value === "string" && /^[a-zA-Z_][a-zA-Z0-9_.:-]{0,79}$/.test(value)
    && !forbiddenNames.some((secret) => value.includes(secret))
  ) ? value : "<redacted-name>";
  const describeFields = (value) => object(value)
    ? Object.keys(value).sort().map((key) => [name(key), type(value[key])])
    : [];
  const tools = Array.isArray(body.tools) ? body.tools : [];
  const toolShape = (tool) => ({
    type: name(kind(tool)),
    name: tool?.name == null ? undefined : name(tool.name),
    defer: tool?.defer_loading == null ? undefined : tool.defer_loading === false ? "off" : "blocked",
    ...(kind(tool) === "namespace" ? {
      fields: describeFields(tool),
      members: Array.isArray(tool.tools) ? tool.tools.map((member) => ({
        type: name(kind(member)),
        name: name(member?.name),
        defer: member?.defer_loading == null ? undefined : member.defer_loading === false ? "off" : "blocked",
      })) : [],
    } : {}),
  });
  const betas = (headers["anthropic-beta"] ?? "").split(",").map((part) => part.trim()).filter(Boolean);
  const edits = body.context_management?.edits;
  const metadataPresent = Object.hasOwn(body, "client_metadata");
  const metadata = body.client_metadata;
  const metadataJsonUtf8Bytes = metadataPresent ? Buffer.byteLength(JSON.stringify(metadata)) : null;
  const flatStringMetadata = object(metadata)
    && Object.entries(metadata).every(([key, value]) => name(key) === key && typeof value === "string");
  const metadataOK = client === "codex" && flatStringMetadata
    && metadataJsonUtf8Bytes <= metadataProbeOnlyLimitBytes;
  const currentTools = tools.every((tool) => client === "claude"
    ? ["implicit", "custom"].includes(kind(tool))
    : ["function", "custom"].includes(kind(tool)));
  const vendorSearch = tools.some((tool) => [tool, ...(Array.isArray(tool?.tools) ? tool.tools : [])]
    .some((member) => /^web_?search/i.test(String(kind(member))) || member?.name === "WebSearch"));
  const candidateTools = !vendorSearch && tools.every((tool) => client === "claude"
    ? object(tool) && ["implicit", "custom"].includes(kind(tool))
    : localCodexTool(tool) || (kind(tool) === "namespace" && localNamespace(tool)));
  const unknown = Object.keys(body).filter((key) => !fields[client].has(key));
  const unsetOr = (value, allowed) => value == null || value === allowed;
  const unsupportedOption = client === "claude"
    ? !unsetOr(body.service_tier, "standard_only") || !unsetOr(body.inference_geo, "global")
    : !unsetOr(body.service_tier, "default") || !unsetOr(body.reasoning?.mode, "standard")
      || !unsetOr(body.truncation, "disabled") || !unsetOr(body.background, false);
  const badOutput = (value) => value != null && (!Number.isSafeInteger(value) || value <= 0);
  const output = client === "claude" ? body.max_tokens : body.max_output_tokens;
  const commonFailure = body.model !== model ? "UnknownPrice"
    : unsupportedOption ? "UnsupportedOption"
    : body.tools != null && !Array.isArray(body.tools) ? "UnsupportedInput"
    : null;
  const pinned = commonFailure ?? (!currentTools ? "PaidTool"
    : unknown.length || badOutput(output) ? "UnsupportedOption" : "shape-accepted");
  const proposed = summary ? "refuse-summary"
    : commonFailure ?? (!candidateTools ? "PaidTool"
      : unknown.some((key) => key !== "client_metadata" || !metadataOK) || badOutput(output)
        ? "UnsupportedOption" : "shape-accepted");

  return {
    fields: describeFields(body),
    headers: Object.keys(headers).sort().map(name),
    betas: betas.map((beta) => /^[a-z0-9-]+-\d{4}-\d{2}-\d{2}$/.test(beta)
      ? name(beta) : "<redacted-beta>"),
    tools: tools.map(toolShape),
    vendorSearch,
    contextEdits: Array.isArray(edits) ? edits.map((edit) => name(edit?.type)) : [],
    contextManagement: Object.hasOwn(body, "context_management"),
    clientMetadata: metadataPresent ? {
      type: type(metadata), fields: describeFields(metadata),
      jsonUtf8Bytes: metadataJsonUtf8Bytes, probeOnlyLimitBytes: metadataProbeOnlyLimitBytes,
      flatStrings: flatStringMetadata,
      flatStringsWithinProbeBound: metadataOK,
    } : null,
    pinned,
    proposed,
  };
}

function sse(response, events) {
  response.writeHead(200, { "content-type": "text/event-stream" });
  response.end(events.map((event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(""));
}

export function reply(response, client, body, serial, result) {
  if (client === "claude") {
    const message = {
      id: `msg_${serial}`, type: "message", role: "assistant", model: body.model,
      stop_reason: null, stop_sequence: null, content: [],
      usage: { input_tokens: 64, output_tokens: 0, cache_creation_input_tokens: 0, cache_read_input_tokens: 0 },
    };
    const block = result.tool
      ? { type: "tool_use", id: result.id, name: result.tool, input: result.args }
      : { type: "text", text: result.text };
    const stop = result.tool ? "tool_use" : "end_turn";
    if (body.stream !== true) {
      json(response, 200, { ...message, stop_reason: stop, content: [block],
        usage: { ...message.usage, output_tokens: 3 } });
      return;
    }
    sse(response, [
      { type: "message_start", message },
      { type: "content_block_start", index: 0,
        content_block: result.tool ? { ...block, input: {} } : { ...block, text: "" } },
      { type: "content_block_delta", index: 0, delta: result.tool
        ? { type: "input_json_delta", partial_json: JSON.stringify(result.args) }
        : { type: "text_delta", text: result.text } },
      { type: "content_block_stop", index: 0 },
      { type: "message_delta", delta: { stop_reason: stop, stop_sequence: null }, usage: { output_tokens: 3 } },
      { type: "message_stop" },
    ]);
    return;
  }
  const item = result.tool
    ? { type: "function_call", id: `fc_${serial}`, call_id: result.id, name: result.tool,
      namespace: result.namespace, arguments: JSON.stringify(result.args), status: "completed" }
    : { type: "message", id: `out_${serial}`, role: "assistant", phase: "final_answer",
      status: "completed", content: [{ type: "output_text", text: result.text, annotations: [] }] };
  const context = { id: `resp_${serial}`, object: "response", model: body.model };
  sse(response, [
    { type: "response.created", response: context },
    { type: "response.output_item.added", output_index: 0,
      item: result.tool ? { ...item, arguments: "" } : { ...item, content: [] } },
    ...(!result.tool ? [{ type: "response.output_text.delta", output_index: 0,
      content_index: 0, item_id: item.id, delta: result.text }] : []),
    { type: "response.output_item.done", output_index: 0, item },
    { type: "response.completed", response: { ...context, status: "completed", output: [item],
      end_turn: !result.tool, usage: { input_tokens: 64, output_tokens: 3, total_tokens: 67,
        input_tokens_details: { cached_tokens: 0 }, output_tokens_details: { reasoning_tokens: 0 } } } },
  ]);
}

export function json(response, status, body) {
  response.writeHead(status, { "content-type": "application/json" });
  response.end(JSON.stringify(body));
}

export function refusal(response, client, message, status = 400) {
  const error = { type: "invalid_request_error", message };
  json(response, status, client === "claude"
    ? { type: "error", error } : { error: { ...error, code: "invalid_request" } });
}
