import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { sameStamp } from "../data/kept";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type { Common_LimitPolicy as Policy } from "../ipc/wire.generated";
import { strings } from "../strings";
import { planHasNoAccounts } from "./empty-project-plan";
import {
  keepSettingsFocus,
  settingsDraftOffline,
  type ProjectSettingsDraft,
} from "./project-settings-draft";
import "./limit-policy.css";

const words = strings.accounts.limitPolicy;
const projectAnchor = "project-limit-policy";
const accountsAnchor = "project-account-plan";

export const projectLimitPolicyHref = (projectId: string) =>
  `/?project=${encodeURIComponent(projectId)}&tab=settings#${projectAnchor}`;

type Reading = Result<"account.limit_policy.get">;
type Draft = {
  revision: number;
  inherited: boolean;
  percent: string;
  action: Policy["action"];
};
type Edit = Draft & {
  instance: string | undefined;
  defaultRevision: number;
  changed: boolean;
};

function wholePercent(value: string): boolean {
  return (
    /^[0-9]{1,3}$/.test(value) && Number(value) >= 1 && Number(value) <= 100
  );
}

function draftOf(reading: Reading, project: boolean): Draft {
  return {
    revision: reading.revision,
    inherited: project && reading.override === null,
    percent: String(reading.effective.used_percent),
    action: reading.effective.action,
  };
}

export function LimitPolicySettings(props: {
  core: CoreActions;
  actions: AccountActions;
  projectId?: string;
  projectDraft?: ProjectSettingsDraft;
}) {
  return (
    <Show
      when={
        props.actions.limitPolicy &&
        (props.projectDraft || props.actions.limitPolicy.available())
      }
    >
      <Show keyed when={props.projectId ?? "common"}>
        {(scope) => (
          <LimitPolicyForm
            core={props.core}
            actions={props.actions}
            projectDraft={props.projectDraft}
            projectId={scope === "common" ? undefined : scope}
          />
        )}
      </Show>
    </Show>
  );
}

function LimitPolicyForm(props: {
  core: CoreActions;
  actions: AccountActions;
  projectId: string | undefined;
  projectDraft?: ProjectSettingsDraft | undefined;
}) {
  const id = props.projectId;
  const title = createUniqueId();
  const mode = createUniqueId();
  const action = createUniqueId();
  const offlineId = createUniqueId();
  let section: HTMLElement | undefined;
  onSettled(() => {
    if (id && location.hash === `#${projectAnchor}`) {
      section?.focus({ preventScroll: true });
      section?.scrollIntoView();
    }
  });

  const [reading, setReading] = createSignal<{
    scope: Reading;
    common: Policy;
  }>();
  const [draft, setDraft] = createSignal<Edit>();
  const dirty = () => !!draft()?.changed;
  if (props.projectDraft) createEffect(dirty, props.projectDraft.onDirty);
  const [revisionConflict, setRevisionConflict] = createSignal(false);
  const [readFailed, setReadFailed] = createSignal(false);
  const [saveFailed, setSaveFailed] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [saved, setSaved] = createSignal(false);
  const [retry, setRetry] = createSignal(0);
  const live = createMemo(() => props.core.connection().state === "live");
  const policy = () => props.actions.limitPolicy;
  const period = createMemo(
    () =>
      [
        props.core.terminalClient(),
        live(),
        props.projectDraft?.available() ?? true,
        policy(),
      ] as const,
    { equals: sameStamp },
  );
  const inputs = createMemo(
    () => [period(), policy()?.stamp(id), retry()] as const,
    { equals: sameStamp },
  );
  const [verifiedFor, setVerifiedFor] =
    createSignal<ReturnType<typeof inputs>>();
  const verified = () => verifiedFor() === inputs();
  const currentReading = () =>
    !props.projectDraft || verifiedFor()?.[0] === period();
  const unavailable = () =>
    !!props.projectDraft && live() && !props.projectDraft.available();
  const conflict = () => revisionConflict() || (unavailable() && dirty());
  let active = true;
  onCleanup(() => (active = false));

  createEffect(inputs, (asked, previous) => {
    const [[client, connected, available, policy]] = asked;
    setReadFailed(false);
    if (props.projectDraft && previous && previous[0] !== asked[0]) {
      setSaving(false);
      setSaved(false);
      setSaveFailed(false);
    } else if (!props.projectDraft && previous?.[0][0] !== client && draft()) {
      setRevisionConflict(true);
    }
    if (!connected || !available || !policy) return;
    const wanted = () => active && inputs() === asked;
    void (async () => {
      try {
        const [scope, common] = await Promise.all([
          policy.get(id),
          id ? policy.get() : undefined,
        ]);
        if (!wanted()) return;
        if (common && scope.default_revision !== common.revision) {
          // The common value changed between the two replies. Avoid pairing old and new.
          setReadFailed(true);
          return;
        }
        const edited = draft();
        if (
          edited &&
          (edited.revision !== scope.revision ||
            (props.projectDraft &&
              edited.changed &&
              (edited.instance !== client?.welcome.core.instance_id ||
                (edited.inherited &&
                  edited.defaultRevision !== scope.default_revision))))
        ) {
          setRevisionConflict(true);
        }
        setReading({ scope, common: common?.effective ?? scope.effective });
        setVerifiedFor(asked);
      } catch {
        if (wanted()) setReadFailed(true);
      }
    })();
  });

  const [pool, setPool] = createSignal<
    | NonNullable<Result<"account.plan.get">["plan"]>
    | Result<"account.project.get">["settings"]
  >();
  if (id) {
    const poolInputs = createMemo(
      () =>
        [
          props.actions.shownConnection(),
          props.actions.projectRevision(id),
          live(),
          props.projectDraft?.available() ?? true,
        ] as const,
      { equals: sameStamp },
    );
    createEffect(poolInputs, (asked) => {
      setPool(undefined);
      if (!asked[2] || !asked[3]) return;
      void (async () => {
        try {
          const plan = props.actions.planAvailable()
            ? await props.actions.getPlan(id)
            : undefined;
          if (!active || poolInputs() !== asked) return;
          const selection =
            plan?.mode === "managed" && plan.plan
              ? plan.plan
              : (await props.actions.getProject(id)).settings;
          if (active && poolInputs() === asked) setPool(selection);
        } catch {
          // A failed account read does not tell us the pool is empty.
        }
      })();
    });
  }
  const empty = () => {
    const selection = pool();
    return (
      selection &&
      ("overflow" in selection
        ? planHasNoAccounts(selection, props.actions.list())
        : selection.allowed.length === 0)
    );
  };
  const offer = () => {
    const value = reading()?.scope;
    if (!currentReading() && !dirty()) return;
    return draft() ?? (value && draftOf(value, Boolean(id)));
  };
  const editable = () =>
    live() && verified() && !saving() && !conflict() && !saveFailed();
  if (props.projectDraft)
    keepSettingsFocus(
      () => section,
      () => !live(),
    );
  const displayCommon = () =>
    currentReading() ? reading()?.common : undefined;
  const commonLabel = () => {
    const common = displayCommon();
    return common
      ? words.commonValue(common.used_percent, common.action === "move")
      : words.useCommon;
  };
  const percentValid = () => {
    const value = offer();
    return value && (value.inherited || wholePercent(value.percent));
  };
  const differs = (current: Draft | undefined, value: Reading | undefined) => {
    if (!current || !value) return false;
    if (id && current.inherited !== (value.override === null)) return true;
    return (
      !current.inherited &&
      (Number(current.percent) !== value.effective.used_percent ||
        current.action !== value.effective.action)
    );
  };
  const changed = () => differs(offer(), reading()?.scope);

  function edit(part: Partial<Omit<Draft, "revision">>) {
    const current = offer();
    const value = reading()?.scope;
    if (!editable() || !current || !value) return;
    const edited = draft();
    const next = { ...current, ...part };
    setDraft({
      ...next,
      instance: edited?.changed
        ? edited.instance
        : period()[0]?.welcome.core.instance_id,
      defaultRevision:
        edited?.changed && next.inherited === current.inherited
          ? edited.defaultRevision
          : value.default_revision,
      changed: differs(next, value),
    });
    setSaved(false);
  }

  function reload() {
    if (props.projectDraft) section?.focus({ preventScroll: true });
    setDraft(undefined);
    setSaved(false);
    setRevisionConflict(false);
    setSaveFailed(false);
    setVerifiedFor(undefined);
    setRetry((count) => count + 1);
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const current = offer();
    const value = reading()?.scope;
    const source = period();
    const policy = source[3];
    if (
      !editable() ||
      !current ||
      !value ||
      !policy ||
      !percentValid() ||
      !changed()
    )
      return;
    const wanted = () => active && (!props.projectDraft || period() === source);
    const args: Args<"account.limit_policy.set"> = {
      ...(id ? { project_id: id } : {}),
      expected_revision: current.revision,
      policy: current.inherited
        ? null
        : { used_percent: Number(current.percent), action: current.action },
    };
    setSaving(true);
    setSaved(false);
    try {
      await policy.set(args);
      if (!wanted()) return;
      setDraft(undefined);
      setRevisionConflict(false);
      setVerifiedFor(undefined);
      setRetry((count) => count + 1);
      setSaved(true);
    } catch (error) {
      if (!wanted()) return;
      if (error instanceof CoreError && error.code === "conflict")
        setRevisionConflict(true);
      else setSaveFailed(true);
    } finally {
      if (wanted()) setSaving(false);
    }
  }

  function chooseAccounts(event: MouseEvent) {
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    )
      return;
    event.preventDefault();
    history.replaceState(null, "", `#${accountsAnchor}`);
    const target = document.getElementById(accountsAnchor);
    target?.focus({ preventScroll: true });
    target?.scrollIntoView();
  }

  return (
    <section
      id={id ? projectAnchor : "common-limit-policy"}
      class="settings-section limit-policy"
      aria-labelledby={title}
      tabindex={-1}
      ref={(element) => (section = element)}
    >
      <h4 id={title}>{words.title}</h4>
      <p class="muted">{words.scope}</p>
      <p class="muted">{words.help}</p>
      <p class="muted">{words.unmeasured}</p>
      <Show when={currentReading() && empty()}>
        <p class="accounts-warning">{words.noAccounts}</p>
        <a href={`#${accountsAnchor}`} onClick={chooseAccounts}>
          {words.chooseAccounts}
        </a>
      </Show>
      <Show when={offer()}>
        {(value) => (
          <form onSubmit={(event) => void save(event)}>
            <fieldset disabled={!editable()} class="settings-group">
              <Show when={id && (reading()?.common || props.projectDraft)}>
                <div role="radiogroup" aria-labelledby={title}>
                  <label class="check">
                    <input
                      type="radio"
                      name={mode}
                      checked={value().inherited}
                      onChange={() => edit({ inherited: true })}
                    />
                    <span>{commonLabel()}</span>
                  </label>
                  <label class="check">
                    <input
                      type="radio"
                      name={mode}
                      checked={!value().inherited}
                      onChange={() => edit({ inherited: false })}
                    />
                    <span>{words.custom}</span>
                  </label>
                </div>
              </Show>
              <label class="limit-policy-field">
                <span>{words.percent}</span>
                <input
                  type="text"
                  inputmode="numeric"
                  class="limit-policy-percent"
                  value={
                    value().inherited
                      ? (displayCommon()?.used_percent?.toString() ?? "")
                      : value().percent
                  }
                  readonly={value().inherited}
                  aria-invalid={percentValid() ? "false" : "true"}
                  onInput={(event) =>
                    edit({ percent: event.currentTarget.value })
                  }
                />
              </label>
              <div role="radiogroup" aria-labelledby={action}>
                <span id={action}>{words.action}</span>
                <label class="check">
                  <input
                    type="radio"
                    name={`${action}-choice`}
                    disabled={value().inherited}
                    checked={
                      (value().inherited
                        ? displayCommon()?.action
                        : value().action) === "move"
                    }
                    onChange={() => edit({ action: "move" })}
                  />
                  <span>{words.move}</span>
                </label>
                <label class="check">
                  <input
                    type="radio"
                    name={`${action}-choice`}
                    disabled={value().inherited}
                    checked={
                      (value().inherited
                        ? displayCommon()?.action
                        : value().action) === "wait_for_reset"
                    }
                    onChange={() => edit({ action: "wait_for_reset" })}
                  />
                  <span>{words.waitForReset}</span>
                </label>
              </div>
              <Show when={!percentValid()}>
                <p role="alert">{words.invalidPercent}</p>
              </Show>
              <button
                type="submit"
                class="ov-button primary"
                disabled={!editable() || !changed() || !percentValid()}
                aria-describedby={
                  props.projectDraft && !live() ? offlineId : undefined
                }
              >
                {words.save}
              </button>
            </fieldset>
          </form>
        )}
      </Show>
      <Show when={props.projectDraft && !live()}>
        <p id={offlineId} class="muted" role="status">
          {dirty() ? settingsDraftOffline() : strings.handover.disconnected}
        </p>
      </Show>
      <Show
        when={
          (!props.projectDraft || live()) &&
          !verified() &&
          !readFailed() &&
          !conflict() &&
          !saveFailed()
        }
      >
        <p role="status">
          {live() ? words.loading : strings.handover.disconnected}
        </p>
      </Show>
      <Show when={saved() && verified()}>
        <p role="status">{words.saved}</p>
      </Show>
      <Show
        when={
          (!props.projectDraft || live()) &&
          (conflict() || saveFailed() || readFailed())
        }
      >
        <p role="alert">
          {conflict()
            ? words.conflict
            : saveFailed()
              ? words.saveFailed
              : words.loadFailed}
        </p>
        <button
          type="button"
          class="ov-button quiet"
          disabled={!live() || saving()}
          onClick={reload}
        >
          {words.reload}
        </button>
      </Show>
    </section>
  );
}
