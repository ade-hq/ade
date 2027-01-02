// «Восстановление» from the role's menu (recovery.md, owner policy): the
// owner's three switches, the PM that hears of the outcome, who brings the
// role back, and where its recovery stands. Only the owner's window and
// phone save it (`role.recovery.set`); every switch is off until turned on.
import { shownRoleTitle } from "../team/role-titles";
import { Show, createSignal, createUniqueId, onSettled } from "solid-js";
import type {
  Common_AccountClient,
  Common_RecoveryAuthority,
  Common_RoleRecovery,
} from "../ipc/wire.generated";
import { focusQuietly } from "../actions/arrival";
import { Dropdown } from "../shell/Dropdown";
import { useNotice } from "../shell/notice";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { strings } from "../strings";
import { useControlActions } from "./ApprovalRows";
import {
  freshRecoveryNote,
  recoveryReasonWords,
  recoveryWaitsFor,
  successorChargeNote,
} from "./comes-back";
import { ErrorMessage, createAnswerView } from "./parts";
import "./control.css";

const text = () => strings.control.recovery;

const authorities: readonly Common_RecoveryAuthority[] = [
  "none",
  "ade",
  "duty",
  "outside",
];

/** «Ждёт сброса лимита, следующая проверка в 14:00» or the last outcome. */
export function recoveryStatus(
  recovery: Common_RoleRecovery | undefined,
  client?: Common_AccountClient,
): string | null {
  if (!recovery) return null;
  const t = text();
  if (recovery.state !== "idle") {
    // A reason that has no words here is never shown: the state alone says it.
    const waiting =
      recovery.state === "waiting"
        ? recoveryWaitsFor(recovery, client)
        : undefined;
    if (
      waiting &&
      (recovery.waiting === "extra_charges_unanswered" ||
        recovery.waiting === "claude_copy_approval")
    )
      return waiting;
    const parts = [
      waiting ?? t.states[recovery.state],
      recovery.next_check_at ? t.nextCheck(recovery.next_check_at) : null,
    ].filter((part): part is string => part !== null);
    return parts.join(", ");
  }
  const last = recovery.last;
  if (!last) return t.states.idle;
  if (last.successor_charges)
    return successorChargeNote(last.successor_charges);
  if (last.reason === "handover_transcript_unavailable")
    return t.unreadableConversation;
  const replacement = freshRecoveryNote(last);
  if (replacement) return replacement;
  return t.last(
    t.outcomes[last.outcome],
    t.causes[last.cause],
    recoveryReasonWords(last.reason, client) ?? null,
    last.at,
  );
}

/** A switch is on while «Никто» stands, so nobody brings the role back. */
export function nobodyReturns(
  policy:
    | Pick<
        Common_RoleRecovery,
        "on_reboot" | "on_reset" | "on_crash" | "authority"
      >
    | undefined,
): boolean {
  return (
    policy?.authority === "none" &&
    (policy.on_reboot || policy.on_reset || policy.on_crash)
  );
}

export function RecoveryForm(props: {
  roleId: string;
  projectId: string;
  title: string;
  client: Common_AccountClient;
  onClose: () => void;
}) {
  const actions = useControlActions();
  const notice = useNotice();
  const pmId = createUniqueId();
  const authorityId = createUniqueId();
  const dutyId = createUniqueId();
  const statusId = createUniqueId();
  const nobodyId = createUniqueId();
  const current = () => actions()?.recovery(props.roleId);
  const saved = current();
  const [onReboot, setOnReboot] = createSignal(saved?.on_reboot ?? false);
  const [onReset, setOnReset] = createSignal(saved?.on_reset ?? false);
  const [onCrash, setOnCrash] = createSignal(saved?.on_crash ?? false);
  const [pm, setPm] = createSignal(saved?.pm_role_id ?? "");
  const [authority, setAuthority] = createSignal<Common_RecoveryAuthority>(
    saved?.authority ?? "none",
  );
  const [duty, setDuty] = createSignal(saved?.duty_role_id ?? "");
  const [drained, setDrained] = createSignal(false);
  // The first switch turned on while «Никто» stands chooses adehq, in the same
  // form. Once the person has chosen in the field, no switch changes it until
  // the form is opened again.
  let authorityChosen = false;
  const chooseAuthority = (value: Common_RecoveryAuthority) => {
    authorityChosen = true;
    setAuthority(value);
  };
  const turn = (set: (on: boolean) => void) => (on: boolean) => {
    if (
      on &&
      !authorityChosen &&
      authority() === "none" &&
      !onReboot() &&
      !onReset() &&
      !onCrash()
    )
      setAuthority("ade");
    set(on);
  };
  const unanswered = () =>
    nobodyReturns({
      on_reboot: onReboot(),
      on_reset: onReset(),
      on_crash: onCrash(),
      authority: authority(),
    });
  // Taking the session from an outside launcher needs the owner's word that
  // it and its crash watch are off, the launches they already started have
  // finished and their processes have exited (recovery.md, one recovery
  // authority).
  const leavingOutside = () =>
    current()?.authority === "outside" && authority() !== "outside";
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  let form: HTMLFormElement | undefined;
  // From the palette's other tab, without a scroll (arrival.ts).
  onSettled(() =>
    focusQuietly(form?.querySelector<HTMLElement>('input[role="switch"]')),
  );
  const roles = () => actions()?.projectRoles(props.projectId) ?? [];
  const duties = () => roles().filter((role) => role.duty);
  const save = async () => {
    const control = actions();
    if (!control) return;
    setBusy(true);
    setError(null);
    try {
      await control.setRecovery({
        role_id: props.roleId,
        on_reboot: onReboot(),
        on_reset: onReset(),
        on_crash: onCrash(),
        ...(pm() ? { pm_role_id: pm() } : {}),
        authority: authority(),
        ...(authority() === "duty" && duty() ? { duty_role_id: duty() } : {}),
        ...(leavingOutside() && drained() ? { outside_drained: true } : {}),
        expect_revision: current()?.revision ?? 0,
      });
      notice.say(text().saved(props.title));
      props.onClose();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      class="core-form role-recovery-form"
      aria-label={text().title}
      aria-describedby={statusId}
      ref={(element) => (form = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        props.onClose();
      }}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <div class="role-set-head">
        <h5>{text().title}</h5>
        <button
          type="button"
          class="icon-button quiet"
          aria-label={strings.control.role.close}
          onClick={() => props.onClose()}
        >
          <span aria-hidden="true">×</span>
        </button>
      </div>
      <p class="muted">{text().lead}</p>
      <p id={statusId} class="role-recovery-status" role="status">
        {recoveryStatus(current(), props.client) ?? text().states.idle}
      </p>
      <Show when={current()?.restarted_at}>
        {(at) => (
          <p class="role-recovery-status" data-restarted="">
            {text().restarted(at())}
          </p>
        )}
      </Show>
      <div class="role-recovery-switches">
        <SettingsSwitch
          label={text().onReboot}
          checked={onReboot()}
          onChange={turn(setOnReboot)}
        />
        <SettingsSwitch
          label={text().onReset}
          checked={onReset()}
          onChange={turn(setOnReset)}
        />
        <SettingsSwitch
          label={text().onCrash}
          hint={text().crashHint}
          checked={onCrash()}
          onChange={turn(setOnCrash)}
        />
      </div>
      <div class="single-agent-field">
        <label for={authorityId}>{text().authority}</label>
        <Dropdown
          anchored
          id={authorityId}
          label={text().authority}
          value={authority()}
          options={authorities.map((value) => ({
            value,
            label: text().authorities[value],
            hint: text().authorityHints[value],
          }))}
          onChange={chooseAuthority}
          describedBy={unanswered() ? nobodyId : undefined}
        />
        <Show when={unanswered()}>
          <p id={nobodyId} class="role-recovery-nobody">
            {text().nobodyReturns}
          </p>
        </Show>
      </div>
      <Show when={authority() === "duty"}>
        <div class="single-agent-field">
          <label for={dutyId}>{text().dutyRole}</label>
          <Dropdown
            anchored
            id={dutyId}
            label={text().dutyRole}
            value={duty()}
            options={[
              { value: "", label: text().dutyDefault },
              ...duties().map((role) => ({
                value: role.id,
                label: shownRoleTitle(role),
              })),
            ]}
            onChange={setDuty}
          />
        </div>
      </Show>
      <Show when={leavingOutside()}>
        <SettingsSwitch
          label={text().drained}
          hint={text().drainedHint}
          checked={drained()}
          onChange={setDrained}
        />
      </Show>
      <div class="single-agent-field">
        <label for={pmId}>{text().pm}</label>
        <Dropdown
          anchored
          id={pmId}
          label={text().pm}
          value={pm()}
          options={[
            { value: "", label: text().pmDefault },
            ...roles().map((role) => ({
              value: role.id,
              label: shownRoleTitle(role),
            })),
          ]}
          onChange={setPm}
        />
      </div>
      <p class="muted">{text().account}</p>
      <div class="approval-actions">
        <button
          type="submit"
          class="primary"
          disabled={busy() || (leavingOutside() && !drained())}
        >
          {strings.control.role.save}
        </button>
        <button type="button" class="quiet" onClick={() => props.onClose()}>
          {strings.control.role.cancel}
        </button>
      </div>
      <Show when={error()}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </form>
  );
}
