import {
  Match,
  Show,
  Switch,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { CoreError } from "../ipc/client";
import type { Common_AdapterRole } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { ClientSetup } from "../wizard/ClientSetup";
import { problemText, setupLabel, setupNeed } from "../wizard/creation";
import { onReturn } from "../wizard/plan-check";
import { namedArgs } from "./launch-account";
import { ErrorMessage } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";

/** The role already exists. Ask for an account on its saved client before its first start. */
export function SavedRoleStart(props: {
  controls: ProjectTerminalActions;
  role: Common_AdapterRole;
  open: boolean;
}) {
  const { controls } = props;
  const id = createUniqueId();
  const [attempt, recheck] = createSignal(0);
  const [result, setResult] = createSignal<
    { accountId: string; label: string } | { error: unknown } | null
  >(null);
  const [setup, setSetup] = createSignal(false);
  const [accountChoice, chooseAccount] = createSignal("");
  let button: HTMLButtonElement | undefined;
  const review = () => recheck((count) => count + 1);
  onReturn(review);

  createEffect(
    () => {
      const accounts = controls.accounts();
      return (
        props.open &&
        accounts && {
          accounts,
          connected: controls.client(),
          listed: accounts.list(),
          installed: [...accounts.installs().values()].filter(
            (install) => install.state === "succeeded",
          ).length,
          role_id: props.role.id,
          client: props.role.client,
          project_id: controls.projectId(),
          account_id: accountChoice() || undefined,
          revision: accounts.projectRevision(controls.projectId()),
          refusal: controls.startRefusal(props.role.key),
          attempt: attempt(),
        }
      );
    },
    (input) => {
      setResult(null);
      if (!input || !input.connected) return;
      let live = true;
      const { accounts, role_id, client, project_id, account_id } = input;
      void accounts.resolve({ role_id, client, project_id, account_id }).then(
        ({ binding, account }) => {
          if (!live) return;
          setResult({ accountId: binding.account_id, label: account.label });
          if (setup()) close();
        },
        (error: unknown) => {
          if (live) setResult({ error });
        },
      );
      return () => {
        live = false;
      };
    },
  );

  const failure = () => {
    const checked = result();
    return checked && "error" in checked ? checked : null;
  };
  const ready = () => {
    const checked = result();
    return checked && "accountId" in checked ? checked : null;
  };
  const problem = () => {
    const error = failure()?.error;
    if (!(error instanceof CoreError)) return null;
    const need = setupNeed(error.payload);
    return need ? { error: error.payload, need } : null;
  };
  const accountsHere = () =>
    controls
      .accounts()
      ?.list()
      .filter((account) => account.client === props.role.client) ?? [];
  const offerChoice = () =>
    accountChoice() ||
    (problem()?.need !== "install" && problem() && accountsHere().length > 0);
  function close() {
    setSetup(false);
    onSettled(() => button?.focus());
  }
  function start() {
    const account = ready();
    if (!account) return;
    const { key, title, client } = props.role;
    controls.mutateRole("agent.start", {
      project_id: controls.projectId(),
      role: { key, title },
      client,
      client_chosen: true,
      cwd: { kind: "project" },
      ...namedArgs(props.role),
      account_id: account.accountId,
    });
  }

  return (
    <div class="saved-role-start" data-waiting-start="" tabindex="-1">
      <Show when={offerChoice()}>
        <Dropdown
          label={strings.wizard.core.pickAccount}
          value={accountChoice()}
          options={[
            { value: "", label: strings.wizard.core.launchOrder },
            ...accountsHere().map((account) => ({
              value: account.id,
              label: account.label,
            })),
          ]}
          disabled={controls.busy()}
          onChange={chooseAccount}
        />
      </Show>
      <Switch
        fallback={
          <p class="muted" role="status">
            {strings.accounts.plan.checking}
          </p>
        }
      >
        <Match when={ready()}>
          {(account) => (
            <>
              <p class="muted" translate="no">
                {account().label}
              </p>
              <button
                ref={(element) => (button = element)}
                type="button"
                class="ov-button"
                disabled={controls.busy()}
                aria-label={strings.team.roster.live.start(props.role.title)}
                onClick={start}
              >
                {strings.team.roster.live.startShort}
              </button>
            </>
          )}
        </Match>
        <Match when={problem()}>
          {(blocked) => (
            <>
              <p class="muted">
                {problemText(blocked().error, controls.accounts()?.list())}
              </p>
              <button
                ref={(element) => (button = element)}
                type="button"
                class="ov-button"
                aria-expanded={setup() ? "true" : "false"}
                aria-controls={setup() ? id : undefined}
                onClick={() => {
                  setSetup(true);
                  onSettled(() => document.getElementById(id)?.focus());
                }}
              >
                {setupLabel(blocked().need)}
              </button>
            </>
          )}
        </Match>
        <Match when={failure()}>
          {(failed) => (
            <>
              <ErrorMessage error={failed().error} lineOnly />
              <button type="button" class="ov-button" onClick={review}>
                {strings.wizard.agents.retry}
              </button>
            </>
          )}
        </Match>
      </Switch>
      <Show when={setup()}>
        <ClientSetup
          id={id}
          client={props.role.client}
          actions={controls.accounts()}
          onClose={close}
          savedRole
        />
      </Show>
    </div>
  );
}
