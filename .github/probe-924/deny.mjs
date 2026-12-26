// A hook before a tool: refuses the start of a helper agent and says why.
console.log(JSON.stringify({ hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: "NO-ROOM the limit has no room for one more helper" } }));
