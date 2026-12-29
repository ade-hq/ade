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
}) {
  return (
    <Show when={props.actions.limitPolicy?.available()}>
      <Show keyed when={props.projectId ?? "common"}>
        {(scope) => (
          <LimitPolicyForm
            core={props.core}
            actions={props.actions}
            policy={props.actions.limitPolicy!}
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
  policy: NonNullable<AccountActions["limitPolicy"]>;
  projectId: string | undefined;
}) {
  const id = props.projectId;
  const title = createUniqueId();
  const mode = createUniqueId();
  const action = createUniqueId();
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
  const [draft, setDraft] = createSignal<Draft>();
  const [verified, setVerified] = createSignal(false);
  const [revisionConflict, setRevisionConflict] = createSignal(false);
  const [readFailed, setReadFailed] = createSignal(false);
  const [saveFailed, setSaveFailed] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [saved, setSaved] = createSignal(false);
  const [retry, setRetry] = createSignal(0);
  const live = () => props.core.connection().state === "live";
  const inputs = createMemo(
    () =>
      [
        props.actions.shownConnection(),
        live(),
        props.policy.stamp(id),
        retry(),
      ] as const,
    { equals: sameStamp },
  );
  let active = true;
  onCleanup(() => (active = false));

  createEffect(inputs, (asked, previous) => {
    setVerified(false);
    setReadFailed(false);
    if (previous && previous[0] !== asked[0] && draft()) {
      // Revisions may start over on a different core. Require a new review.
      setRevisionConflict(true);
    }
    if (!asked[1]) return;
    const wanted = () => active && inputs() === asked;
    void (async () => {
      try {
        const [scope, common] = await Promise.all([
          props.policy.get(id),
          id ? props.policy.get() : undefined,
        ]);
        if (!wanted()) return;
        if (common && scope.default_revision !== common.revision) {
          // The common value changed between the two replies. Avoid pairing old and new.
          setReadFailed(true);
          return;
        }
        const edited = draft();
        if (edited && edited.revision !== scope.revision)
          setRevisionConflict(true);
        setReading({ scope, common: common?.effective ?? scope.effective });
        setVerified(true);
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
        ] as const,
      { equals: sameStamp },
    );
    createEffect(poolInputs, (asked) => {
      setPool(undefined);
      if (!asked[2]) return;
      void (async () => {
        try {
          const plan = props.actions.planAvailable()
            ? await props.actions.getPlan(id)
            : undefined;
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
    return draft() ?? (value && draftOf(value, Boolean(id)));
  };
  const editable = () =>
    live() && verified() && !saving() && !revisionConflict() && !saveFailed();
  const percentValid = () => {
    const value = offer();
    return value && (value.inherited || wholePercent(value.percent));
  };
  const changed = () => {
    const current = offer();
    const value = reading()?.scope;
    if (!current || !value) return false;
    if (id && current.inherited !== (value.override === null)) return true;
    return (
      !current.inherited &&
      (Number(current.percent) !== value.effective.used_percent ||
        current.action !== value.effective.action)
    );
  };

  function edit(part: Partial<Omit<Draft, "revision">>) {
    const current = offer();
    if (!editable() || !current) return;
    setDraft({ ...current, ...part });
    setSaved(false);
  }

  function reload() {
    setDraft(undefined);
    setSaved(false);
    setRevisionConflict(false);
    setSaveFailed(false);
    setVerified(false);
    setRetry((count) => count + 1);
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const current = offer();
    const value = reading()?.scope;
    if (!editable() || !current || !value || !percentValid() || !changed())
      return;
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
      await props.policy.set(args);
      if (!active) return;
      setDraft(undefined);
      setRevisionConflict(false);
      setVerified(false);
      setRetry((count) => count + 1);
      setSaved(true);
    } catch (error) {
      if (!active) return;
      if (error instanceof CoreError && error.code === "conflict")
        setRevisionConflict(true);
      else setSaveFailed(true);
    } finally {
      if (active) setSaving(false);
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
      <Show when={empty()}>
        <p class="accounts-warning">{words.noAccounts}</p>
        <a href={`#${accountsAnchor}`} onClick={chooseAccounts}>
          {words.chooseAccounts}
        </a>
      </Show>
      <Show when={offer()}>
        {(value) => (
          <form onSubmit={(event) => void save(event)}>
            <fieldset disabled={!editable()} class="settings-group">
              <Show when={Boolean(id) && reading()?.common}>
                {(common) => (
                  <div role="radiogroup" aria-labelledby={title}>
                    <label class="check">
                      <input
                        type="radio"
                        name={mode}
                        checked={value().inherited}
                        onChange={() => edit({ inherited: true })}
                      />
                      <span>
                        {words.commonValue(
                          common().used_percent,
                          common().action === "move",
                        )}
                      </span>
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
                )}
              </Show>
              <label class="limit-policy-field">
                <span>{words.percent}</span>
                <input
                  type="text"
                  inputmode="numeric"
                  class="limit-policy-percent"
                  value={
                    value().inherited
                      ? String(reading()?.common.used_percent)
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
                        ? reading()?.common.action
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
                        ? reading()?.common.action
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
                disabled={!changed() || !percentValid()}
              >
                {words.save}
              </button>
            </fieldset>
          </form>
        )}
      </Show>
      <Show
        when={
          !verified() && !readFailed() && !revisionConflict() && !saveFailed()
        }
      >
        <p role="status">
          {live() ? words.loading : strings.handover.disconnected}
        </p>
      </Show>
      <Show when={saved() && verified()}>
        <p role="status">{words.saved}</p>
      </Show>
      <Show when={revisionConflict() || saveFailed() || readFailed()}>
        <p role="alert">
          {revisionConflict()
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
