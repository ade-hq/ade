import { expect, it, vi } from "vitest";
import { CoreHarness } from "../ipc/fake/harness";
import { fixtureWelcome } from "../ipc/fake/core";
import { fromBase64, type Args } from "../ipc/wire";
import { InputWriter } from "./input";

it("serializes paste chunks and keyboard input, then drops the tail of an ambiguous write", async () => {
  const core = new CoreHarness();
  const client = await core.connect({
    ...fixtureWelcome,
    limits: { ...fixtureWelcome.limits, max_input_bytes: 2 },
  });
  const writer = new InputWriter();
  const target = { stream: 1, generation: 1 };
  const current = () => true;
  const paste = writer.write(client, target, Uint8Array.of(1, 2, 3), current);
  const key = writer.write(client, target, Uint8Array.of(4), current);
  await vi.waitFor(() => expect(core.requests).toHaveLength(1));
  // The keyboard request cannot overtake any chunk of the paste.
  const first = core.requests[0];
  if (!first) throw new Error("No paste request");
  expect(fromBase64((first.args as Args<"terminal.input">).data)).toEqual(
    Uint8Array.of(1, 2),
  );
  core.onRequest = (request) => {
    const { data } = request.args as Args<"terminal.input">;
    core.reply(request, { written: fromBase64(data).length });
  };
  core.reply(first, { written: 2 });
  await Promise.all([paste, key]);
  expect(
    core.requests.map(({ args }) => [
      ...fromBase64((args as Args<"terminal.input">).data),
    ]),
  ).toEqual([[1, 2], [3], [4]]);

  core.onRequest = () => core.disconnect();
  await expect(
    writer.write(client, target, Uint8Array.of(5, 6, 7), current),
  ).rejects.toThrow("Connection interrupted");
  expect(core.requests).toHaveLength(4);
});
