import { Show, createSignal } from "solid-js";
import { accountSettingsId } from "../accounts/AccountPlanStatus";
import type { CoreClient } from "../ipc/client";
import type { Common_Terminal } from "../ipc/wire.generated";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { heldLine } from "./letters-held";
import { RoleAction, dropRepeatedEnter } from "./RoleTabHeader";
import { waitsForDecision } from "./waits-for-decision";

const text = strings.terminal.role.lettersHeld;

/** Why the letters of this tab wait, with the ways out of it. */
export function LettersHeldLine(props: {
  terminal: Common_Terminal;
  client: CoreClient | null | undefined;
  busy: string | undefined;
  stop: { label: string; reason: string | undefined; run: () => void };
}) {
  const held = () => props.terminal.letters_held;
  /** Its account in «Настройки», where only a new sign-in brings the letters. */
  const signInHref = () => {
    const { accounts, agent } = props.terminal;
    const account =
      held()?.signed_out &&
      accounts?.find(({ client }) => client === agent?.client);
    return (
      account &&
      `${settingsHref("accounts")}#${accountSettingsId(account.account_id)}`
    );
  };
  /** adehq cannot hold the turn that the end of the agent's own background work begins. */
  const ownWork = () => {
    if (!waitsForDecision(props.terminal)) return undefined;
    const kind = props.terminal.background?.kind;
    return kind && (kind === "command" ? text.ownCommand : text.ownWork);
  };
  /** The `id` of the one that was pressed. The core takes the line away. */
  const [pressed, setPressed] = createSignal<string>();
  const [failed, setFailed] = createSignal<string>();
  /**
   * The `id` that was here as a press began. The button stays while the payer changes under it, and
   * a press answers only for what the person saw when they began it. Of the keys only Enter and
   * Space press a button.
   */
  let seen: string | undefined;
  const begins = (event: Event) => {
    if (
      event instanceof KeyboardEvent &&
      (event.repeat || !["Enter", " "].includes(event.key))
    )
      return;
    seen = held()?.id;
  };

  async function goOn() {
    const { client, terminal } = props;
    const id = terminal.letters_held?.id;
    const other = seen !== undefined && seen !== id;
    seen = undefined;
    if (!client || !id || other || pressed() === id) return;
    setPressed(id);
    setFailed(undefined);
    try {
      await client.request("agent.go_on", { terminal_id: terminal.id, id });
    } catch {
      // Where something else pays by now, its own line is here with another id, and its own press.
      if (pressed() !== id) return;
      setPressed(undefined);
      setFailed(id);
    }
  }

  return (
    <Show when={held()}>
      {(now) => (
        <div
          class="role-tab-limit"
          data-letters-held={now().id}
          ref={(element) => {
            element.addEventListener("keydown", dropRepeatedEnter, true);
            element.addEventListener("keydown", begins, true);
            element.addEventListener("pointerdown", begins, true);
          }}
        >
          <p role="status">
            {heldLine(now(), props.terminal.agent?.client)}
            <Show when={ownWork()}> {ownWork()}</Show>
            <Show when={failed() === now().id}> {text.failed}</Show>
          </p>
          <Show when={signInHref()}>
            {(href) => (
              <RoleAction
                label={strings.accounts.plan.signIn}
                run={(event) => followInApp(event, href())}
                compact
              />
            )}
          </Show>
          {/* Without a sign-in a turn would fail, and the letter with it. */}
          <Show
            when={
              !now().signed_out &&
              props.client?.welcome.features.includes("letters_held")
            }
          >
            <RoleAction
              label={text.goOn}
              reason={pressed() === now().id ? text.going : props.busy}
              run={() => void goOn()}
              keepFocus={pressed() === now().id}
              compact
            />
          </Show>
          <RoleAction
            label={props.stop.label}
            reason={props.stop.reason}
            run={props.stop.run}
            compact
          />
        </div>
      )}
    </Show>
  );
}
