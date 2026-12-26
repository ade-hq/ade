// «Права новых ролей» (control.md 4.1 and section 10): the app-wide permission a
// new role copies, and the separate action that puts it on the roles that exist.
import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { CoreActions } from "../data/projects-source";
import type { Result } from "../ipc/wire";
import type { Common_RolePermission } from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { createAction, createAnswerView, ErrorMessage } from "./parts";
import { permissionName } from "./role-permission";
import { settingText } from "./settings-registry";

const id = "new_roles_permission";
const text = strings.rolePermission.newRoles;

/** What the open dialog asks: the setting the person saw and how many roles it changes. */
interface Offer {
  permission: Common_RolePermission;
  roles: number;
}

export function NewRolesPermission(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const heading = createUniqueId();
  const lines = createUniqueId();
  const consequence = createUniqueId();
  const [offer, setOffer] = createSignal<Offer>();
  const [done, setDone] =
    createSignal<Partial<Result<"role.apply_permission_default">>>();
  let dialog: HTMLDialogElement | undefined;
  let opener: HTMLButtonElement | undefined;
  let shown = true;
  onSettled(() => () => {
    shown = false;
  });
  createEffect(offer, (open) => {
    if (open && dialog && !dialog.open) dialog.showModal();
  });
  const close = () => {
    if (dialog?.open) dialog.close();
    setOffer(undefined);
    opener?.focus({ preventScroll: true });
  };

  /** Counts the roles as they are now, then asks; with none to change it says so. */
  async function ask(permission: Common_RolePermission, unasked = false) {
    const roles = await props.core.rolesToChange(permission);
    if (!shown) return;
    if (roles) setOffer({ permission, roles });
    else if (!unasked) setDone({ changed: 0 });
  }
  const answer = createAnswerView(action.error, action.running);
  const refusal = (control?: string) => (
    <Show when={answer.at(control) && action.error()}>
      {(error) => <ErrorMessage error={error()} plain place={answer.place} />}
    </Show>
  );
  const change = (permission: Common_RolePermission) => {
    if (permission === props.core.newRolesPermission()) return;
    answer.pressed("choice");
    setDone(undefined);
    void action.run(async () => {
      await props.core.setNewRolesPermission(permission);
      // Turning it off offers nothing: the owner lowers the roles with the button.
      if (permission === "full") await ask(permission, true);
    }, "shown");
  };
  const apply = () => {
    const asked = offer();
    close();
    answer.pressed();
    if (asked)
      void action.run(async () => {
        setDone(await props.core.applyNewRolesPermission(asked.permission));
      });
  };
  const said = () => {
    const counts = done();
    if (!counts) return undefined;
    return counts.changed ? text.changed(counts.changed) : text.none;
  };
  /** The window and the paired phone are the owner; the demo has no core. */
  const canChange = () => {
    const kind = props.core.terminalClient()?.welcome.principal.kind;
    return kind === "owner" || kind === "phone";
  };

  return (
    <Show when={props.core.newRolesPermission()}>
      {(permission) => (
        <div class="new-roles-setting">
          <div class="settings-row">
            <span class="settings-row-text">
              <span>{settingText(id, "label")}</span>
              <span class="muted">{settingText(id, "description")}</span>
            </span>
            <Dropdown
              label={settingText(id, "label")}
              value={permission()}
              disabled={!canChange()}
              busy={action.running()}
              describedBy={permission() === "full" ? consequence : undefined}
              options={(["default", "full"] as const).map((value) => ({
                value,
                label: permissionName(value),
              }))}
              onChange={change}
            />
          </div>
          {refusal("choice")}
          {/* The dialog says it too, but it does not open while there are no roles to change. */}
          <Show when={permission() === "full"}>
            <p id={consequence} class="new-roles-consequence">
              {strings.rolePermission.fullNoteGeneric}
            </p>
          </Show>
          <div class="new-roles-apply">
            <p class="muted" role="status">
              {said()}
            </p>
            <button
              type="button"
              ref={(element) => (opener = element)}
              disabled={!canChange()}
              aria-disabled={action.running() ? "true" : undefined}
              onClick={() => {
                if (action.running()) return;
                answer.pressed();
                setDone(undefined);
                void action.run(() => ask(permission()), "shown");
              }}
            >
              {text.apply}
            </button>
          </div>
          {refusal()}
          <dialog
            ref={(element) => (dialog = element)}
            class="core-dialog"
            aria-labelledby={heading}
            aria-describedby={lines}
            onCancel={(event) => {
              event.preventDefault();
              close();
            }}
          >
            <Show when={offer()}>
              {(asked) => (
                <div class="core-form">
                  <h2 id={heading}>{text.apply}</h2>
                  <div id={lines}>
                    <p>
                      {text.count(
                        asked().roles,
                        permissionName(asked().permission),
                      )}
                    </p>
                    <Show when={asked().permission === "full"}>
                      <p>{strings.rolePermission.fullNoteGeneric}</p>
                    </Show>
                    <p>{text.nextStart}</p>
                  </div>
                  <div class="core-form-actions">
                    <button type="button" class="primary" onClick={apply}>
                      {text.confirm}
                    </button>
                    <button type="button" autofocus onClick={close}>
                      {text.notNow}
                    </button>
                  </div>
                </div>
              )}
            </Show>
          </dialog>
        </div>
      )}
    </Show>
  );
}
