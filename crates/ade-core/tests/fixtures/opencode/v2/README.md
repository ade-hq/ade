# OpenCode 2 fixture payloads

Synthetic payloads for the 2.4.1 and 2.5.1 local server adapters. The usage
event and assistant message fields come from the pinned
[step schema](https://github.com/anomalyco/opencode/blob/d98c6c183c72d0f9aa66108721b2a27c04936df2/packages/schema/src/session-event.ts#L371-L404)
and [message endpoint](https://github.com/anomalyco/opencode/blob/d98c6c183c72d0f9aa66108721b2a27c04936df2/packages/protocol/src/groups/message.ts).
The scope directory is added by the test. The first two steps share the same
token semantics. The failed message omits tokens so the stream evidence
supplies them. The third response has no usage in either source.

The Console payload uses the [usage limits source](https://github.com/anomalyco/opencode/blob/d98c6c183c72d0f9aa66108721b2a27c04936df2/packages/core/src/usage-limits.ts).
Its Go entitlement has two windows and a shared workspace budget.
