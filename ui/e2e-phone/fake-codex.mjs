// ADE-1206. The account probe and the tab use the same executable.
// Only the tab records input, before any shell or line editor can change it.
import { appendFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [, , capture, ...args] = process.argv;
if (args.includes("--version")) {
  console.log("codex-cli 0.180.0");
} else if (args.includes("app-server")) {
  const answers = {
    initialize: { userAgent: "fixture" },
    "account/read": {
      requiresOpenaiAuth: true,
      account: { type: "chatgpt", planType: "plus" },
    },
    "account/rateLimits/read": {
      rateLimits: {
        limitId: "codex",
        primary: {
          usedPercent: 20,
          windowDurationMins: 300,
          resetsAt: Math.floor(Date.now() / 1000) + 3600,
        },
      },
    },
    "config/read": { config: {} },
  };
  for await (const line of createInterface({ input: process.stdin })) {
    const { id, method } = JSON.parse(line);
    if (id !== undefined && Object.hasOwn(answers, method))
      console.log(JSON.stringify({ id, result: answers[method] }));
  }
} else {
  process.stdin.setRawMode(true);
  process.stdin.on("data", (bytes) => appendFileSync(capture, bytes));
  process.stdout.write("ADE-1206 ready\r\n");
}
