// The client field of every form that starts an agent: the same clients, in the order of the
// accounts screen, and the same reason beside one that cannot be chosen yet (ADE-572).
import { createEffect, createMemo, createSignal } from "solid-js";
import { accountClients } from "../accounts/clients";
import type { AccountActions } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountClientInfo,
} from "../ipc/wire.generated";
import type { DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";
import { ClientMark } from "./ClientMark";
import { clientOffer } from "./client-offer";

export function createClientChoice(
  actions: () => AccountActions | null,
  /** The form is on the screen; until then nothing is asked. */
  shown: () => boolean = () => true,
  includeLocal = false,
) {
  const [found, setFound] = createSignal<readonly Common_AccountClientInfo[]>();
  const accounts = () => actions()?.list() ?? [];
  const offer = (client: Common_AccountClient) =>
    clientOffer(client, accounts(), found());

  // What is installed matters only while OpenCode has no account. A read that failed, as on a lost
  // connection, is made again when the accounts come anew.
  const [failed, setFailed] = createSignal<readonly Common_Account[]>();
  const asked = createMemo(() => {
    const current = shown() ? actions() : null;
    if (
      !current ||
      found() ||
      (!includeLocal && offer("open_code2") === "open")
    )
      return null;
    return failed() === accounts() ? null : current;
  });
  const request = () => {
    // Followed for its connection: a read that the last one lost is made again.
    actions();
    return { current: asked() };
  };
  createEffect(request, ({ current }) => {
    if (!current) return;
    let live = true;
    current.detect().then(
      ({ clients }) => {
        if (live) setFound(clients);
      },
      (error: unknown) => {
        if (live && !notConnected(error)) setFailed(accounts());
      },
    );
    return () => {
      live = false;
    };
  });

  // Closed, the form forgets what was found: a person installs OpenCode and opens it again.
  createEffect(shown, (open) => {
    if (open) return;
    setFound(undefined);
    setFailed(undefined);
  });

  /** Those a start can go to now. */
  const open = createMemo(
    () => accountClients.filter((client) => offer(client) === "open"),
    { equals: (before, after) => before.join() === after.join() },
  );

  /** `current` stays in the list whatever was found: the form or the agent stands on it. */
  const options = (
    current?: Common_AccountClient,
    /** The form's answer can wait for an account, so none is needed to choose (ADE-817). */
    mayWait = false,
  ): DropdownOption<Common_AccountClient>[] =>
    accountClients
      .filter((client) => client === current || offer(client) !== "none")
      .map((client) => ({
        value: client,
        label: strings.accounts.clients[client],
        icon: () => <ClientMark client={client} />,
        ...(!mayWait &&
          offer(client) === "needsAccount" && {
            disabled: true,
            hint: strings.accounts.openCodeNeedsAccount,
          }),
      }));

  const local = () =>
    found()?.find((entry) => entry.client === "open_code2")?.local_server;
  /** Asked for OpenCode's own server support, and not yet answered or refused. */
  const localPending = () =>
    includeLocal &&
    shown() &&
    Boolean(actions()) &&
    !found() &&
    failed() !== accounts();
  return { open, options, local, localPending };
}

export type ClientChoice = ReturnType<typeof createClientChoice>;
