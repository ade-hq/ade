import { appendFileSync, mkdirSync } from "node:fs";
import type { Reporter, TestCase, TestResult } from "@playwright/test/reporter";

export default class PhoneOpenReporter implements Reporter {
  printsToStdio() {
    return true;
  }

  onTestEnd(test: TestCase, result: TestResult) {
    const dir = "artifacts/phone/ade-1263";
    mkdirSync(dir, { recursive: true });
    appendFileSync(
      `${dir}/round-results.jsonl`,
      JSON.stringify({
        round: test.repeatEachIndex + 1,
        status: result.status,
        durationMs: result.duration,
        treeAssertion: result.errors.some(
          ({ message }) =>
            message?.includes(".xterm-accessibility-tree") &&
            message.includes("ADE-1206 ready"),
        ),
      }) + "\n",
    );
  }
}
