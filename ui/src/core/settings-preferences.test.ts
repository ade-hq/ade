// Mac-2: a window that meets a core older than `terminal_option_as_meta`
// keeps the device's value of that setting, and only of that setting: every
// other error still reaches the caller (platform.md 8).
import { flush } from "solid-js";
import { expect, it } from "vitest";
import type { CoreActions } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import { optionAsMeta } from "../terminal/preferences";
import { readPreference, savePreference } from "./settings-preferences";

function refusal(code: "not_found" | "unavailable" | "permission_denied") {
  return new CoreError({
    code,
    message: "The core refused the setting",
    retryable: false,
    admitted: false,
    details: {},
  });
}

/** An owner's core that answers each setting from `answers` or refuses it. */
function olderCore(
  answers: Record<string, ReturnType<typeof refusal> | boolean>,
) {
  const answer = async (_op: string, args: { id: string }) => {
    const known = answers[args.id];
    if (known === undefined || known instanceof CoreError)
      throw known ?? refusal("not_found");
    return { configured: true, value: known };
  };
  const client = {
    welcome: { principal: { kind: "owner" } },
    request: answer,
  } as unknown as CoreClient;
  const core = { terminalClient: () => client } as unknown as CoreActions;
  return { client, core };
}

it("reads past an older core that lacks Option as Meta", async () => {
  const { client } = olderCore({ terminal_screen_reader: true });
  await expect(
    readPreference(client, "terminal_option_as_meta"),
  ).resolves.toBeUndefined();
  await expect(
    readPreference(client, "terminal_screen_reader"),
  ).resolves.toEqual({ configured: true, value: true });
});

it("keeps Option as Meta on the device when an older core lacks it", async () => {
  const { core } = olderCore({});
  await savePreference(core, "terminal_option_as_meta", true);
  flush();
  expect(optionAsMeta()).toBe(true);
});

it("still reports every other error of the core", async () => {
  const { client, core } = olderCore({
    terminal_option_as_meta: refusal("unavailable"),
  });
  await expect(
    readPreference(client, "terminal_option_as_meta"),
  ).rejects.toThrow(CoreError);
  await expect(readPreference(client, "language")).rejects.toThrow(CoreError);
  await expect(
    savePreference(core, "terminal_screen_reader", true),
  ).rejects.toThrow(CoreError);

  const { core: refusing } = olderCore({
    terminal_option_as_meta: refusal("permission_denied"),
  });
  await expect(
    savePreference(refusing, "terminal_option_as_meta", false),
  ).rejects.toThrow(CoreError);
});
