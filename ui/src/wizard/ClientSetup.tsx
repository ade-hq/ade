// A client's own part of «Настройки» › «Аккаунты», opened in the wizard under
// what it stops (ADE-664): the same install, adding and sign-in, so the person
// never leaves the project they are making.
import { Show, createSignal, onSettled } from "solid-js";
import {
  ClientAccounts,
  newerAccountDetection,
} from "../accounts/AccountsSettings";
import { userHome } from "../accounts/homePath";
import { ErrorMessage, useCore } from "../core/parts";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type { Result } from "../ipc/wire";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import { signedIn } from "./creation";
import { onReturn } from "./plan-check";

const text = strings.wizard.core.setup;
const accountsText = strings.accounts;

interface SetupProps {
  id: string;
  client: Common_AccountClient;
  onClose: () => void;
  savedRole?: boolean;
  onDefaultOffer?: (open: boolean) => void;
}

export function ClientSetup(
  props: SetupProps & { actions: AccountActions | null },
) {
  const core = useCore();
  if (!core) return null;
  return (
    <Show when={props.actions} keyed>
      {(actions) => (
        <Setup
          id={props.id}
          client={props.client}
          onClose={props.onClose}
          savedRole={props.savedRole}
          onDefaultOffer={props.onDefaultOffer}
          core={core}
          actions={actions}
        />
      )}
    </Show>
  );
}

function Setup(
  props: SetupProps & { core: CoreActions; actions: AccountActions },
) {
  const [detected, setDetected] = createSignal<Result<"account.detect"> | null>(
    null,
  );
  const [failure, setFailure] = createSignal<{ cause: unknown } | null>(null);
  let turn = 0;
  function acceptDetection(found: Result<"account.detect">) {
    setDetected((previous) => newerAccountDetection(previous, found));
    setFailure(null);
  }
  function detect() {
    const mine = ++turn;
    props.actions.detect().then(
      (found) => {
        if (mine !== turn) return;
        acceptDetection(found);
      },
      (cause: unknown) => {
        if (mine === turn) setFailure({ cause });
      },
    );
  }
  onSettled(detect);
  onReturn(detect);

  const info = () =>
    detected()?.clients.find((entry) => entry.client === props.client) ?? null;
  // The vendor's page is the only way where the core offers no install.
  const byHand = () => {
    const found = info();
    return !!found && !found.installed && !found.install;
  };
  // As the accounts screen tells it: a desktop that reconnects is the owner's.
  const remote = () => {
    const principal = props.core.terminalClient()?.welcome.principal.kind;
    return principal !== undefined && principal !== "owner";
  };
  const needsSignIn = () =>
    !props.actions
      .list()
      .some((account) => account.client === props.client && signedIn(account));

  return (
    <section
      id={props.id}
      class="accounts wizard-setup"
      aria-label={text.title(accountsText.clients[props.client])}
      tabindex="-1"
    >
      <Show when={!props.savedRole}>
        <p class="muted">{text.kept}</p>
      </Show>
      <Show when={remote() && needsSignIn()}>
        <p class="muted">
          {props.savedRole ? accountsText.signInOnHost : text.remote}
        </p>
      </Show>
      <Show when={byHand()}>
        <p class="muted">{text.byHand(accountsText.clients[props.client])}</p>
      </Show>
      <Show when={!detected() && !failure()}>
        <p class="core-progress" role="status">
          {accountsText.detecting}
        </p>
      </Show>
      <Show when={failure()}>
        {(problem) => (
          <>
            <p class="accounts-warning">{accountsText.detectFailed}</p>
            <ErrorMessage error={problem().cause} />
          </>
        )}
      </Show>
      <ClientAccounts
        inPlace
        core={props.core}
        actions={props.actions}
        client={props.client}
        info={info()}
        home={userHome(detected()?.clients)}
        candidates={
          detected()?.candidates.filter(
            (candidate) => candidate.client === props.client,
          ) ?? []
        }
        onDetected={acceptDetection}
        onChanged={detect}
        onDefaultOffer={props.onDefaultOffer}
      />
      <div class="core-form-actions">
        <button type="button" class="quiet" onClick={() => props.onClose()}>
          {accountsText.installClient.close}
        </button>
      </div>
    </section>
  );
}
