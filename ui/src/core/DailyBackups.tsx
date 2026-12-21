import {
  For,
  Match,
  Show,
  Switch,
  createContext,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  useContext,
} from "solid-js";
import { isRendered } from "../format";
import { dailyBackupsText as text, dailyCopyDate } from "./daily-backups-copy";
import type { DailyBackups, DailyCopy } from "./daily-backups";
import "./daily-backups.css";

export const DailyBackupsContext = createContext<DailyBackups>();

function CopyDetails(props: { copy: DailyCopy; number?: number }) {
  return (
    <dl class="daily-copy-details">
      <div>
        <dt>{text().verified}</dt>
        <dd>
          <time datetime={props.copy.date}>{dailyCopyDate(props.copy)}</time>
          <Show when={props.number}>
            {(position) => <span> · {text().copyNumber(position())}</span>}
          </Show>
        </dd>
      </div>
      <div>
        <dt>{text().schema}</dt>
        <dd>{props.copy.schema}</dd>
      </div>
    </dl>
  );
}

function ConfirmDailyCopy(props: {
  backups: DailyBackups;
  copy: DailyCopy;
  number?: number;
  pending?: boolean;
  navigation?: string;
  current: () => boolean;
}) {
  const titleId = createUniqueId();
  const warningId = createUniqueId();
  const [selected, setSelected] = createSignal<DailyCopy>();
  let dialog: HTMLDialogElement | undefined;
  let opener: HTMLButtonElement | undefined;
  let navigationVersion = 0;

  function canChoose() {
    return (
      props.current() &&
      !props.backups.activity() &&
      (props.pending || !props.backups.notice())
    );
  }

  function close() {
    setSelected(undefined);
    if (dialog?.open) dialog.close();
    if (opener && isRendered(opener)) opener.focus({ preventScroll: true });
  }

  function open() {
    if (
      !opener ||
      !isRendered(opener) ||
      !canChoose() ||
      !dialog?.isConnected ||
      dialog.open
    )
      return;
    setSelected(props.copy);
    dialog.showModal();
  }

  function confirm() {
    const copy = selected();
    if (
      !copy ||
      copy !== props.copy ||
      !dialog?.open ||
      !opener ||
      !isRendered(opener) ||
      !canChoose()
    )
      return;
    const from = location.href;
    const version = navigationVersion;
    const trigger = opener;
    close();
    void props.backups
      .restore(
        copy,
        props.pending === true,
        () =>
          navigationVersion === version &&
          location.href === from &&
          isRendered(trigger) &&
          props.current(),
      )
      .then(() => {
        if (location.href === from && document.activeElement === document.body)
          document
            .getElementById("daily-recovery-title")
            ?.focus({ preventScroll: true });
      });
  }

  createEffect(
    () => canChoose(),
    (allowed) => {
      if (!allowed && dialog?.open) close();
    },
  );
  function changeNavigation() {
    navigationVersion++;
    if (dialog?.open) close();
  }
  createEffect(() => props.navigation, changeNavigation);
  onSettled(() => {
    window.addEventListener("popstate", changeNavigation);
    return () => window.removeEventListener("popstate", changeNavigation);
  });
  onCleanup(() => dialog?.close());

  return (
    <>
      <button
        type="button"
        ref={(el) => (opener = el)}
        disabled={!canChoose()}
        onClick={open}
      >
        {props.pending ? text().retry : text().choose}
      </button>
      <dialog
        class="core-dialog daily-confirm"
        ref={(el) => (dialog = el)}
        aria-labelledby={titleId}
        aria-describedby={warningId}
        onCancel={(event) => {
          event.preventDefault();
          close();
        }}
        onClose={() => {
          if (!dialog?.open && selected()) close();
        }}
      >
        <h2 id={titleId}>
          {props.pending ? text().retryTitle : text().confirmTitle}
        </h2>
        <CopyDetails copy={props.copy} number={props.number} />
        <p class="daily-warning" id={warningId}>
          {text().warning}
        </p>
        <div class="daily-actions">
          <button type="button" autofocus onClick={close}>
            {text().cancel}
          </button>
          <button type="button" class="daily-confirm-action" onClick={confirm}>
            {props.pending ? text().confirmRetry : text().restore}
          </button>
        </div>
      </dialog>
    </>
  );
}

function DailyPicker(props: { backups: DailyBackups }) {
  const backups = props.backups;
  const title = createUniqueId();
  type Listed = NonNullable<Awaited<ReturnType<DailyBackups["list"]>>>;
  const [listed, setListed] = createSignal<{
    revision: number;
    reply: Listed;
  }>();
  let button: HTMLButtonElement | undefined;
  const visible = () => !!button && isRendered(button);
  const listing = () => {
    const value = listed();
    return value?.revision === backups.revision() ? value.reply : undefined;
  };
  const choices = () => {
    const value = listing();
    return value?.status === "ready" ? value.choices : undefined;
  };

  async function load() {
    if (!visible() || backups.activity() || backups.notice()) return;
    const revision = backups.revision();
    setListed(undefined);
    const reply = await backups.list(visible);
    if (reply && visible() && revision === backups.revision())
      setListed({ revision, reply });
  }

  return (
    <section class="daily-backups" aria-labelledby={title}>
      <h4 id={title}>{text().title}</h4>
      <p class="muted">
        {text().retention} {text().upgrades}
      </p>
      <div class="daily-actions">
        <button
          type="button"
          ref={(el) => (button = el)}
          disabled={
            !!backups.activity() || !!backups.notice() || backups.unsupported()
          }
          onClick={() => void load()}
        >
          {listing() ? text().refresh : text().browse}
        </button>
      </div>
      <div role="status">
        <Switch>
          <Match when={backups.unsupported()}>{text().unsupported}</Match>
          <Match when={backups.activity() === "list"}>{text().reading}</Match>
          <Match when={choices()?.length === 0}>{text().empty}</Match>
          <Match when={listing()} keyed>
            {(value) =>
              value.status !== "ready" &&
              value.status !== "restored" &&
              value.status !== "restart_failed" &&
              text()[value.status]
            }
          </Match>
        </Switch>
      </div>
      <Show when={choices()?.length}>
        <ul class="daily-copy-list">
          <For each={choices()}>
            {(copy) => {
              const same = choices()?.filter(
                (other) =>
                  other.date === copy.date && other.schema === copy.schema,
              );
              const position =
                same && same.length > 1 ? same.indexOf(copy) + 1 : undefined;
              return (
                <li>
                  <CopyDetails copy={copy} number={position} />
                  <ConfirmDailyCopy
                    backups={backups}
                    copy={copy}
                    number={position}
                    current={() =>
                      visible() && choices()?.includes(copy) === true
                    }
                  />
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
    </section>
  );
}

export function DailyBackupSettings() {
  const backups = useContext(DailyBackupsContext);
  return backups && <DailyPicker backups={backups} />;
}

export function DailyBackupRecovery(props: {
  backups: DailyBackups;
  initialFailed: boolean;
  navigation: string;
}) {
  const backups = props.backups;
  const pending = () => {
    const value = backups.notice();
    return value?.kind === "pending" ? value.choice : undefined;
  };
  const problem = () => {
    const value = backups.notice();
    return value?.kind === "uncertain" || value?.kind === "blocked"
      ? value
      : undefined;
  };
  const reconnected = () => {
    const value = backups.notice();
    const instance = backups.instance();
    return (
      value?.kind === "restored" &&
      !!instance &&
      instance !== value.previousInstance
    );
  };

  return (
    <Show
      when={
        backups.notice() ||
        backups.activity() === "restore" ||
        props.initialFailed
      }
    >
      <section class="daily-recovery" aria-labelledby="daily-recovery-title">
        <h2 id="daily-recovery-title" tabindex="-1">
          {text().recovery}
        </h2>
        <div class="daily-messages" role="status">
          <Switch>
            <Match when={backups.activity() === "restore"}>
              <p>{text().restoring}</p>
            </Match>
            <Match when={pending()}>
              <p>{text().pending}</p>
            </Match>
            <Match when={backups.notice()?.kind === "restored"}>
              <p>{reconnected() ? text().connected : text().waiting}</p>
            </Match>
            <Match when={backups.notice()?.kind === "restart_failed"}>
              <p>{text().restart_failed}</p>
            </Match>
            <Match when={problem()} keyed>
              {(value) => (
                <>
                  <Show
                    when={
                      value.kind === "uncertain" && value.status !== "ready"
                    }
                  >
                    <p>{text().uncertain}</p>
                  </Show>
                  <Show
                    when={
                      value.kind !== "uncertain" || value.status !== "failed"
                    }
                  >
                    <p>
                      {value.status === "ready"
                        ? text().cleared
                        : text()[value.status]}
                    </p>
                  </Show>
                </>
              )}
            </Match>
            <Match when={props.initialFailed}>
              <p>{text().failed}</p>
            </Match>
          </Switch>
        </div>
        <Show when={pending()} keyed>
          {(choice) => <CopyDetails copy={choice} />}
        </Show>
        <div class="daily-actions">
          <Show when={pending()} keyed>
            {(choice) => (
              <ConfirmDailyCopy
                backups={backups}
                copy={choice}
                pending
                navigation={props.navigation}
                current={() => pending() === choice}
              />
            )}
          </Show>
          <Show
            when={
              (pending() || problem() || props.initialFailed) &&
              !backups.unsupported()
            }
          >
            <button
              type="button"
              disabled={!!backups.activity()}
              onClick={() => void backups.check()}
            >
              {backups.activity() === "status"
                ? text().reading
                : text().recheck}
            </button>
          </Show>
          <Show
            when={
              reconnected() ||
              backups.notice()?.kind === "restart_failed" ||
              (problem() &&
                (problem()?.status === "ready" || backups.unsupported()))
            }
          >
            <button type="button" onClick={() => backups.dismiss()}>
              {text().dismiss}
            </button>
          </Show>
        </div>
      </section>
    </Show>
  );
}
