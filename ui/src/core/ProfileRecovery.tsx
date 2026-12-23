import {
  For,
  Show,
  createEffect,
  createSignal,
  onCleanup,
  onSettled,
} from "solid-js";
import type {
  ProfileRecoveryActions,
  ProfileRecoveryRegistration,
  ProfileRecoveryReview,
} from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.handover.profile;

export function profileProblem(code: string | null | undefined) {
  switch (code) {
    case "profile_changed":
      return { title: text.changed, next: text.changedNext, binding: true };
    case "profile_missing":
      return { title: text.missing, next: text.missingNext, binding: true };
    case "profile_not_directory":
      return {
        title: text.notDirectory,
        next: text.notDirectoryNext,
        binding: true,
      };
    case "profile_unreadable":
      return {
        title: text.unreadable,
        next: text.unreadableNext,
        binding: true,
      };
    case "unsupported":
      return { title: text.unsupported, next: text.unsupportedNext };
    case "auth_required":
      return { title: text.auth, next: text.authNext };
    case "access_denied":
      return { title: text.denied, next: text.deniedNext };
  }
}

function refusal(error: unknown) {
  const code: string | undefined =
    error instanceof CoreError ? error.code : undefined;
  const problem = profileProblem(code);
  if (problem) return problem.next;
  switch (code) {
    case "permission_denied":
    case "capability_revoked":
      return text.deniedNext;
    case "unauthenticated":
    case "session_expired":
      return text.authNext;
    case "unknown_op":
    case "unsupported_version":
      return text.upgrade;
    case "conflict":
    case "not_found":
    case "invalid_argument":
    case "approval_invalid":
      return text.reviewAgain;
  }
}

type Progress =
  | { stage: "reviewing"; accountId: string }
  | {
      stage: "review" | "confirming";
      accountId: string;
      review: ProfileRecoveryReview;
    }
  | {
      stage: "success";
      accountId: string;
      receipt: ProfileRecoveryRegistration;
    }
  | { stage: "error"; accountId: string; message: string };

export function ProfileRecovery(props: {
  headingId: string;
  code: string | null | undefined;
  resolvedId: string | null | undefined;
  client: Common_AccountClient;
  hasAlternative: () => boolean;
  target: string | undefined;
  targetLabel: string | undefined;
  desktopOwner: boolean;
  actions: ProfileRecoveryActions | null;
  connected: () => boolean;
  accountField: () => HTMLElement | null;
  attempted: (accountId: string) => "pending" | "registered" | undefined;
  markAttempt: (accountId: string, attempted: boolean) => void;
  registered: (receipt: ProfileRecoveryRegistration) => void;
  selectable: (accountId: string) => boolean;
  select: (accountId: string) => void;
}) {
  const [progress, setProgress] = createSignal<Progress>();
  let active = true;
  let card: HTMLElement | undefined;
  let heading: HTMLHeadingElement | undefined;
  let reviewButton: HTMLButtonElement | undefined;
  let cancelPendingButton: HTMLButtonElement | undefined;

  const focus = (where: () => HTMLElement | undefined) => {
    const focused = document.activeElement;
    if (focused !== document.body && !card?.contains(focused)) return;
    onSettled(() => {
      if (
        active &&
        (document.activeElement === focused ||
          document.activeElement === document.body)
      )
        where()?.focus();
    });
  };

  const cancelToken = (review: ProfileRecoveryReview) => {
    if (props.connected())
      void props.actions?.cancel(review.review_id).catch(() => undefined);
  };
  function discard() {
    const current = progress();
    if (current?.stage !== "review" && current?.stage !== "reviewing") return;
    setProgress(undefined);
    if (current.stage === "review") cancelToken(current.review);
  }

  createEffect(
    () => [props.target, props.resolvedId],
    () => {
      const current = progress();
      if (!current) return;
      if (current.stage === "review" || current.stage === "reviewing") {
        if (props.target !== current.accountId) {
          focus(() => props.accountField() ?? undefined);
          discard();
        }
      } else if (props.resolvedId && props.resolvedId !== current.accountId) {
        setProgress(undefined);
      }
    },
  );
  onCleanup(() => {
    active = false;
    const current = progress();
    if (current?.stage === "review") cancelToken(current.review);
  });

  const reviewed = () => {
    const current = progress();
    return current?.stage === "review" && current.accountId === props.target
      ? current
      : undefined;
  };
  const expire = (current: NonNullable<ReturnType<typeof reviewed>>) => {
    focus(() => reviewButton);
    discard();
    setProgress({
      stage: "error",
      accountId: current.accountId,
      message: text.expired,
    });
  };
  createEffect(reviewed, (current) => {
    if (!current) return;
    const timer = setTimeout(
      () => {
        if (reviewed() === current) expire(current);
      },
      Date.parse(current.review.expires_at) - Date.now(),
    );
    return () => clearTimeout(timer);
  });

  async function reviewProfile() {
    const accountId = props.target;
    const actions = props.actions;
    if (
      !accountId ||
      !props.desktopOwner ||
      !actions ||
      props.attempted(accountId) ||
      busy() ||
      reviewed()
    )
      return;
    const request = { stage: "reviewing", accountId } as const;
    focus(() => cancelPendingButton);
    setProgress(request);
    const current = () =>
      active && progress() === request && props.target === accountId;
    try {
      const review = await actions.review(accountId);
      if (!current() || review.account_id !== accountId) {
        cancelToken(review);
        if (current()) {
          focus(() => reviewButton);
          setProgress({ stage: "error", accountId, message: text.reviewAgain });
        }
        return;
      }
      if (!(Date.parse(review.expires_at) > Date.now())) {
        cancelToken(review);
        focus(() => reviewButton);
        setProgress({ stage: "error", accountId, message: text.expired });
        return;
      }
      focus(() => heading);
      setProgress({ stage: "review", accountId, review });
    } catch (error) {
      if (current()) {
        focus(() => reviewButton);
        setProgress({
          stage: "error",
          accountId,
          message: refusal(error) ?? text.reviewFailed,
        });
      }
    }
  }

  async function confirmProfile() {
    const current = reviewed();
    const actions = props.actions;
    if (
      !current ||
      !props.desktopOwner ||
      !actions ||
      props.attempted(current.accountId)
    )
      return;
    if (!(Date.parse(current.review.expires_at) > Date.now())) {
      expire(current);
      return;
    }
    const { accountId, review } = current;
    const request = { ...current, stage: "confirming" } as const;
    focus(() => heading);
    setProgress(request);
    props.markAttempt(accountId, true);
    const visible = () =>
      active &&
      progress() === request &&
      (!props.resolvedId || props.resolvedId === accountId);
    try {
      const receipt = await actions.confirm(review.review_id);
      if (
        receipt.account_id !== accountId ||
        !receipt.new_account_id ||
        receipt.new_account_id === accountId
      ) {
        if (visible())
          setProgress({ stage: "error", accountId, message: text.uncertain });
        return;
      }
      props.registered(receipt);
      if (visible()) {
        focus(() => heading);
        setProgress({ stage: "success", accountId, receipt });
      }
    } catch (error) {
      const message = refusal(error);
      if (message) props.markAttempt(accountId, false);
      if (visible()) {
        focus(() => (message ? reviewButton : heading));
        setProgress({
          stage: "error",
          accountId,
          message: message ?? text.uncertain,
        });
      }
    }
  }

  const cancel = () => {
    focus(() => reviewButton);
    discard();
  };
  const problem = () => profileProblem(props.code);
  const changed = () => props.code === "profile_changed";
  const status = () => {
    const current = progress();
    return !props.resolvedId || props.resolvedId === current?.accountId
      ? current
      : undefined;
  };
  const result = () => {
    const current = status();
    return current?.stage === "success" ? current.receipt : undefined;
  };
  const busy = () =>
    status()?.stage === "reviewing" || status()?.stage === "confirming";
  const message = () => {
    const current = status();
    switch (current?.stage) {
      case "error":
        return current.message;
      case "reviewing":
        return text.reviewing;
      case "confirming":
        return text.registering;
      case "success":
        return props.selectable(current.receipt.new_account_id)
          ? text.registered(current.receipt.label)
          : text.waitingForAccount;
      case "review":
        return;
    }
    const accountId = props.resolvedId;
    const attempted = accountId ? props.attempted(accountId) : undefined;
    if (attempted === "registered") return text.chooseRegistration;
    if (attempted === "pending") return text.uncertain;
    if (changed()) {
      if (props.client !== "codex")
        return props.hasAlternative()
          ? text.tryAccountOrRestoreFolder
          : text.restoreFolder;
      if (!props.target) return text.chooseAccount;
      if (!props.desktopOwner) return text.desktop;
      if (!props.actions) return text.upgrade;
    }
    return problem()?.next;
  };

  return (
    <Show when={problem() || status()}>
      <section
        ref={(element: HTMLElement) => {
          card = element;
        }}
        class="handover-profile handover-line"
        data-tone={result() ? undefined : "warn"}
        aria-labelledby={props.headingId}
        onKeyDown={(event) => {
          if (
            event.key === "Escape" &&
            (reviewed() || status()?.stage === "reviewing")
          ) {
            event.preventDefault();
            cancel();
          }
        }}
      >
        <h6
          id={props.headingId}
          tabindex={-1}
          ref={(element: HTMLHeadingElement) => {
            heading = element;
          }}
        >
          {result() ? text.success : (problem()?.title ?? text.title)}
        </h6>
        <p role="status">{message()}</p>
        <Show when={reviewed()}>
          {(current) => (
            <>
              <p>{text.reviewFor(props.targetLabel ?? "")}</p>
              <p id={`${props.headingId}-identity`}>{text.identity}</p>
              <p id={`${props.headingId}-future`}>{text.future}</p>
              <dl class="handover-profile-impact">
                <div>
                  <dt>{text.default}</dt>
                  <dd>
                    {current().review.was_default
                      ? text.defaultAffected
                      : text.none}
                  </dd>
                </div>
                <For
                  each={[
                    { title: text.projects, items: current().review.projects },
                    { title: text.roles, items: current().review.roles },
                  ]}
                >
                  {({ title, items }) => (
                    <div>
                      <dt>{title}</dt>
                      <dd>
                        <Show when={items.length} fallback={text.none}>
                          <ul>
                            <For each={items}>
                              {(item) => <li translate="no">{item.name}</li>}
                            </For>
                          </ul>
                        </Show>
                      </dd>
                    </div>
                  )}
                </For>
              </dl>
              <div class="handover-profile-actions">
                <button type="button" class="quiet" onClick={cancel}>
                  {text.cancel}
                </button>
                <button
                  type="button"
                  class="primary"
                  aria-describedby={`${props.headingId}-identity ${props.headingId}-future`}
                  onClick={() => void confirmProfile()}
                >
                  {text.register}
                </button>
              </div>
            </>
          )}
        </Show>
        <Show when={status()?.stage === "reviewing"}>
          <button
            type="button"
            class="quiet"
            ref={(element: HTMLButtonElement) => {
              cancelPendingButton = element;
            }}
            onClick={cancel}
          >
            {text.cancel}
          </button>
        </Show>
        <Show
          when={
            props.desktopOwner &&
            props.actions &&
            props.target &&
            !props.attempted(props.target) &&
            !busy() &&
            !reviewed()
          }
        >
          <button
            type="button"
            class="quiet"
            ref={(element: HTMLButtonElement) => {
              reviewButton = element;
            }}
            onClick={() => void reviewProfile()}
          >
            {text.review}
          </button>
        </Show>
        <Show when={result()}>
          {(receipt) => (
            <button
              type="button"
              class="quiet"
              disabled={!props.selectable(receipt().new_account_id)}
              onClick={() => props.select(receipt().new_account_id)}
            >
              {text.select}
            </button>
          )}
        </Show>
      </section>
    </Show>
  );
}
