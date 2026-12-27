import { expect, test, vi } from "vitest";
import { CoreHarness } from "../ipc/fake/harness";
import { createKeySubmission } from "./key-submission";

test.each([
  {
    code: "shutting_down",
    target: { client: "codex" },
    op: "account.key_add",
  },
  {
    code: "slow_consumer",
    target: { account_id: "stand-in-account" },
    op: "account.key_replace",
  },
] as const)(
  "$code during $op keeps the receipt ahead of any retry",
  async ({ code, target, op }) => {
    const original = new CoreHarness();
    const before = await original.connect();
    const key = `stand-in-${crypto.randomUUID()}`;
    const submission = createKeySubmission();
    const sending = submission.send(before, target, key);
    await vi.waitFor(() => expect(original.requests).toHaveLength(1));
    const id = original.requests[0]?.op_id;
    expect(id).toBeDefined();
    expect(original.requests[0]?.op).toBe(op);
    original.frame({
      t: "bye",
      code,
      message: "The core closed the connection",
      reconnect_after_ms: null,
      details: {},
    });
    await expect(sending).resolves.toEqual({
      state: "pending",
      reason: "interrupted",
    });

    const resumed = new CoreHarness();
    const after = await resumed.connect();
    resumed.onRequest = (request) => {
      resumed.reply(request, {
        operation: {
          op_id: id,
          op,
          state: "succeeded",
          phase: null,
          created_at: "2026-12-27T00:00:00Z",
          updated_at: "2026-12-27T00:00:00Z",
        },
      });
    };
    await expect(submission.send(after, target, key)).resolves.toEqual({
      state: "pending",
    });
    expect(resumed.requests).toHaveLength(0);
    await expect(submission.receipt(after)).resolves.toMatchObject({
      state: "succeeded",
      op_id: id,
    });
    expect(resumed.requests.map(({ op, args }) => ({ op, args }))).toEqual([
      { op: "operation.get", args: { op_id: id } },
    ]);
    after.close();
  },
);

for (const admitted of [true, false]) {
  test(`after ClosedHere cuts a key submission, the original receipt is asked first (${admitted ? "found" : "missing"})`, async () => {
    const original = new CoreHarness();
    const beforeBackground = await original.connect();
    const key = crypto.randomUUID();
    const submission = createKeySubmission();
    const target = { client: "codex" } as const;
    const sending = submission.send(beforeBackground, target, key);
    await vi.waitFor(() => expect(original.requests).toHaveLength(1));
    const id = original.requests[0]?.op_id;
    expect(id).toBeDefined();
    beforeBackground.close();
    await expect(sending).resolves.toMatchObject({ state: "pending" });

    const resumed = new CoreHarness();
    const afterBackground = await resumed.connect();
    resumed.onRequest = (request) => {
      if (request.op === "operation.get" && admitted) {
        resumed.reply(request, {
          operation: {
            op_id: id,
            op: "account.key_add",
            state: "succeeded",
            phase: null,
            created_at: "2026-12-27T00:00:00Z",
            updated_at: "2026-12-27T00:00:00Z",
          },
        });
      } else {
        resumed.refuse(request, {
          code: "not_found",
          message: "No operation with that ID.",
          admitted: false,
          retryable: false,
          details: {},
        });
      }
    };
    await expect(
      submission.send(afterBackground, target, key),
    ).resolves.toMatchObject({
      state: "pending",
    });
    expect(resumed.requests).toHaveLength(0);
    const operation = await submission.receipt(afterBackground);
    expect(resumed.requests.map(({ op, args }) => ({ op, args }))).toEqual([
      { op: "operation.get", args: { op_id: id } },
    ]);
    if (admitted) {
      expect(operation?.state).toBe("succeeded");
    } else {
      expect(operation).toBeUndefined();
      await expect(
        submission.send(afterBackground, target, key),
      ).rejects.toMatchObject({
        code: "not_found",
      });
      expect(resumed.requests[1]).toMatchObject({
        op: "account.key_add",
        op_id: id,
      });
    }
    afterBackground.close();
  });
}
