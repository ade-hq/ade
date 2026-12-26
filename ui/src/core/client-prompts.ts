// Whether the client of a start will ask the person when its own settings decide (adapters.md
// 2.1.3). The core reads them again at every question and tells nothing when they change, so an
// open form asks when what it would start changes and when the person comes back to the window.
import { createEffect, createSignal, onCleanup } from "solid-js";
import { notConnected } from "../data/start-reason";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";

type Asked = Args<"agent.client_prompts">;
export type ClientPrompts = Result<"agent.client_prompts">["prompts"];

const text = strings.rolePermission;

/** What stands beside «Как у клиента»; nothing for a client that asks. */
export function clientPromptsLine(
  prompts: ClientPrompts | undefined,
  client: Common_AccountClient,
): string | undefined {
  const name = strings.accounts.clients[client];
  switch (prompts) {
    case "does_not_ask":
      return text.clientDoesNotAsk(name);
    case "reviews":
      return text.clientReviews(name);
    case "unknown":
      return text.clientUnknown(name);
    default:
      return undefined;
  }
}

/** The longest of the lines, for a place that keeps room for the one that comes. */
export const longestClientPromptsLine = (
  client: Common_AccountClient,
): string =>
  [text.clientDoesNotAsk, text.clientReviews, text.clientUnknown]
    .map((line) => line(strings.accounts.clients[client]))
    .reduce((longest, line) => (line.length > longest.length ? line : longest));

/** A core that does not know the question leaves the form as it was before it. */
export function promptsAfterRefusal(error: unknown): ClientPrompts | undefined {
  if (!(error instanceof CoreError)) return undefined;
  return ["unknown_op", "unsupported", "permission_denied"].includes(error.code)
    ? undefined
    : "unknown";
}

/** The core's answer about the start that `args` describes; undefined until it is in. */
export function createClientPrompts(input: {
  client: () => CoreClient | null | undefined;
  args: () => Asked | undefined;
}) {
  const [answer, setAnswer] = createSignal<{
    key: string;
    prompts: ClientPrompts | undefined;
  }>();
  const [returns, setReturns] = createSignal(0);
  const returned = () => setReturns((times) => times + 1);
  window.addEventListener("focus", returned);
  onCleanup(() => window.removeEventListener("focus", returned));
  const key = () => {
    const args = input.args();
    return args && JSON.stringify(args);
  };
  let asked: string | undefined;
  let last:
    | {
        core: CoreClient;
        key: string;
        prompts: ClientPrompts | undefined;
      }
    | undefined;
  createEffect(
    () => ({ core: input.client(), key: key(), returns: returns() }),
    ({ core, key }) => {
      // Another start, or a menu opened again, is not told the answer of the last one. A person
      // who only comes back to the window keeps the line until the new answer is in.
      if (!core || key !== asked) setAnswer(undefined);
      asked = key;
      if (!core || !key) return;
      let active = true;
      const told = (prompts: ClientPrompts | undefined) => {
        if (!active) return;
        last = { core, key, prompts };
        setAnswer({ key, prompts });
      };
      core.request("agent.client_prompts", JSON.parse(key) as Asked).then(
        ({ prompts }) => told(prompts),
        (error: unknown) => {
          // Without a core there is no answer; the next connection asks again.
          if (!notConnected(error)) told(promptsAfterRefusal(error));
        },
      );
      return () => {
        active = false;
      };
    },
  );
  return Object.assign(
    () => {
      const held = answer();
      return held?.key === key() ? held?.prompts : undefined;
    },
    {
      last(args: Asked) {
        return last?.core === input.client() &&
          last?.key === JSON.stringify(args)
          ? last
          : undefined;
      },
    },
  );
}
