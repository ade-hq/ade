// The account and the client the next start of a project's one agent takes, as
// the core names them (accounts.md 3.1 and 3.4), with why there is none.
import { createEffect, createMemo, createSignal } from "solid-js";
import { planReason, reasonClient } from "../accounts/AccountPlanStatus";
import { sameStamp } from "../data/kept";
import type { AccountActions } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import { CoreError } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  unnamedReason,
  withCharged,
  type LaunchPreview,
} from "./launch-account";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { createStartReads } from "./start-reads";

const text = strings.terminal.single;

export type StartSelection = {
  id?: string;
  reason?: string;
  managed?: true;
  /** The plan's own answer: the account with the client and the model it starts. */
  preview?: LaunchPreview;
  /** Asks the core once more; this answer stands until then. */
  again: () => void;
};

export function createSingleStartSelection(
  controls: Pick<
    ProjectTerminalActions,
    "accounts" | "projectId" | "operationError"
  >,
  startClient: () => Common_AccountClient,
  open: () => boolean,
  /** The client the person picked; without one the plan gives it. */
  picked: () => Common_AccountClient | undefined,
) {
  const [selection, setSelection] = createSignal<StartSelection>();
  const [asked, setAsked] = createSignal(0);
  const again = () => setAsked((times) => times + 1);
  const { accounts, projectId } = controls;
  const read = createStartReads();
  let previousActions: AccountActions | null = null;
  let previousClient: Common_AccountClient | undefined;
  let previousPick: Common_AccountClient | undefined;
  // A connection that turns live has these told anew, the page's tab among
  // them. Told the same, nothing is asked again: that would drop the answer to
  // what went out with the subscription (ADE-661).
  const inputs = createMemo(
    () => ({
      actions: open() ? accounts() : null,
      from: accounts()?.pageReads.from(),
      project: projectId(),
      client: startClient(),
      chosen: picked(),
      version: accounts()?.projectRevision(projectId()),
      accounts: accounts()?.list(),
      refusal: controls.operationError(),
      asked: asked(),
    }),
    {
      equals: (previous, next) =>
        sameStamp(Object.values(previous), Object.values(next)),
    },
  );
  createEffect(inputs, ({ actions, client, chosen }) => {
    // Account and plan events refresh the selection without clearing the
    // rings, and so does the next connection to the same core (ADE-658).
    if (
      actions !== previousActions ||
      client !== previousClient ||
      chosen !== previousPick
    )
      setSelection(undefined);
    previousActions = actions;
    previousClient = client;
    previousPick = chosen;
    if (!actions) return;
    let active = true;
    async function select() {
      if (!actions) return;
      try {
        const input = { project_id: projectId(), client };
        const answer = actions.planAvailable()
          ? await read(actions.pageReads, input, chosen, () => active)
          : await actions.pageReads.resolve(input);
        if (!active || !answer) return;
        if ("account" in answer) {
          setSelection({ again, id: answer.account.id });
          return;
        }
        const preview = withCharged(answer.preview, actions);
        setSelection({
          again,
          managed: true,
          id: preview.next?.account_id,
          preview,
          reason: preview.charged
            ? unnamedReason(preview)
            : preview.reason
              ? planReason(
                  preview.reason,
                  reasonClient(preview, actions.list()),
                )
              : undefined,
        });
      } catch (error) {
        // Without a core there is no answer; the next connection asks again.
        if (!active || notConnected(error)) return;
        if (error instanceof CoreError) {
          if (error.code === "no_account") {
            setSelection({
              again,
              reason:
                error.payload.details.reason === "no_default"
                  ? strings.core.noDefaultAccount
                  : text.limitsNoAccount(strings.accounts.clients[client]),
            });
            return;
          }
          const { account_id, reason } = error.payload.details;
          if (typeof account_id === "string") {
            setSelection({
              again,
              id: account_id,
              reason:
                typeof reason === "string" ? planReason(reason) : undefined,
            });
            return;
          }
        }
        setSelection({ again, reason: text.limitsUnavailable });
      }
    }
    void select();
    return () => {
      active = false;
    };
  });
  return selection;
}
