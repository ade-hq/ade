import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  type ParentProps,
} from "solid-js";
import type { CoreActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { PathSegments } from "./parts";

const feature = "project_memory_discovery";
const text = strings.control.memoryDiscovery;

export function memoryAvailable(core: CoreActions | undefined): boolean {
  const welcome = core?.terminalClient()?.welcome;
  return (
    welcome?.principal.kind === "owner" && welcome.features.includes(feature)
  );
}

export function MemoryAdvanced(
  props: ParentProps<{
    discover: boolean;
    detailsRef?: (details: HTMLDetailsElement) => void;
  }>,
) {
  return (
    <Show when={props.discover} fallback={props.children}>
      <details data-memory-advanced="" ref={props.detailsRef}>
        <summary>{text.advanced}</summary>
        {props.children}
      </details>
    </Show>
  );
}

export function MemoryDiscovery(props: {
  core: CoreActions;
  scope: Args<"project.memory_preview">;
  disabled?: boolean;
  revision?: number;
  onSaved?: () => void;
  initial?: Result<"project.memory_preview">;
}) {
  type Preview = Result<"project.memory_preview">;
  const notice = useNotice();
  const [preview, setPreview] = createSignal<Preview | undefined>(
    props.initial,
  );
  const [selected, setSelected] = createSignal(
    props.initial?.files
      .filter((file) => file.state === "suggested")
      .map((file) => file.path) ?? [],
  );
  const [reading, setReading] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [failed, setFailed] = createSignal<"preview" | "confirm">();
  const [saved, setSaved] = createSignal(false);
  let read = 0;
  let initial = !!props.initial;
  let mounted = true;

  onCleanup(() => {
    mounted = false;
    read++;
  });

  async function load(scope: Args<"project.memory_preview">) {
    const turn = ++read;
    const client = props.core.terminalClient();
    setFailed(undefined);
    setReading(true);
    try {
      if (!client) throw new Error("Core unavailable");
      const value = await client.request("project.memory_preview", scope);
      if (turn !== read) return;
      const previous = preview()?.files.filter(
        (file) => file.state === "suggested",
      );
      setSelected((selected) =>
        value.files
          .filter(
            (file) =>
              file.state === "suggested" &&
              (selected.includes(file.path) ||
                !previous?.some((prior) => prior.path === file.path)),
          )
          .map((file) => file.path),
      );
      setPreview(value);
    } catch {
      if (turn === read) setFailed("preview");
    } finally {
      if (turn === read) setReading(false);
    }
  }

  createEffect(
    () => ({
      project: props.scope.project_id,
      role: props.scope.role_id,
      revision: props.revision,
    }),
    ({ project, role }) => {
      if (initial) {
        initial = false;
        return;
      }
      void load({ project_id: project, ...(role && { role_id: role }) });
    },
  );

  const ready = () =>
    selected().length > 0 &&
    !!preview()?.required.every((kind) =>
      preview()?.files.some(
        (file) => file.kind === kind && selected().includes(file.path),
      ),
    );

  async function confirm() {
    const client = props.core.terminalClient();
    if (!client || !ready() || props.disabled || reading() || saving()) return;
    const scope = props.scope;
    setSaving(true);
    setFailed(undefined);
    setSaved(false);
    try {
      await client.request("project.memory_confirm", {
        scope,
        paths: selected(),
      });
      if (!mounted) return;
      setSaved(true);
      notice.say(strings.control.role.rereadSaved);
      props.onSaved?.();
      if (mounted) await load(scope);
    } catch {
      if (mounted) setFailed("confirm");
    } finally {
      if (mounted) setSaving(false);
    }
  }

  const toggle = (path: string, checked: boolean) =>
    setSelected((paths) =>
      checked ? [...paths, path] : paths.filter((value) => value !== path),
    );

  return (
    <div class="memory-discovery">
      <Show when={reading() || saving()}>
        <p role="status">{saving() ? text.saving : text.finding}</p>
      </Show>
      <Show when={failed()}>
        <p class="core-error press-answer" role="alert">
          {failed() === "preview" ? text.readFailed : text.saveFailed}
        </p>
        <button type="button" onClick={() => void load(props.scope)}>
          {strings.control.consents.retry}
        </button>
      </Show>
      <Show when={preview()}>
        {(value) => (
          <>
            <Show
              when={value().files.some((file) => file.state === "suggested")}
            >
              <p>{props.scope.role_id ? text.foundRole : text.foundProject}</p>
            </Show>
            <Show
              when={
                !value().files.length &&
                !value().configured &&
                !saved() &&
                !failed()
              }
            >
              <p>{text.empty}</p>
            </Show>
            <For each={value().files}>
              {(file) => {
                const path = (
                  <span class="memory-path" translate="no">
                    <PathSegments path={file.path} />
                  </span>
                );
                return (
                  <Show
                    when={file.state === "suggested"}
                    fallback={
                      <p>
                        {text.kinds[file.kind]} {path}
                        <br />
                        <span class="muted">{text.states[file.state]}</span>
                      </p>
                    }
                  >
                    <label class="role-reread-toggle">
                      <input
                        type="checkbox"
                        checked={selected().includes(file.path)}
                        disabled={reading() || saving() || props.disabled}
                        onChange={(event) =>
                          toggle(file.path, event.currentTarget.checked)
                        }
                      />
                      <span>
                        {text.kinds[file.kind]} {path}
                      </span>
                    </label>
                  </Show>
                );
              }}
            </For>
            <Show
              when={value().files.some((file) => file.state === "suggested")}
            >
              <Show when={props.scope.role_id}>
                <p>{strings.control.role.rereadHint}</p>
              </Show>
              <Show when={value().required.length > 0 && !ready()}>
                <p>{text.pair}</p>
              </Show>
              <button
                type="button"
                class="primary"
                disabled={
                  !ready() ||
                  !!failed() ||
                  reading() ||
                  saving() ||
                  props.disabled
                }
                onClick={() => void confirm()}
              >
                {text.confirm}
              </button>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}

export function ProjectMemoryOffer(props: { core: CoreActions }) {
  return (
    <Show when={props.core.memoryOffer?.()} keyed>
      {(offer) => (
        <Offer
          core={props.core}
          project={offer.projectId}
          initial={offer.preview}
        />
      )}
    </Show>
  );
}

function Offer(props: {
  core: CoreActions;
  project: string;
  initial: Result<"project.memory_preview">;
}) {
  let dialog: HTMLDialogElement | undefined;
  const title = createUniqueId();
  const close = () => props.core.dismissMemoryOffer?.(props.project);
  onSettled(() => dialog?.showModal());
  return (
    <dialog
      class="core-dialog memory-offer"
      ref={(element) => (dialog = element)}
      aria-labelledby={title}
      onClose={close}
    >
      <h2 id={title}>{strings.control.role.compactionSettings}</h2>
      <p>{strings.control.projectCompaction.afterSummary}</p>
      <MemoryDiscovery
        core={props.core}
        scope={{ project_id: props.project }}
        initial={props.initial}
      />
      <p>{strings.control.projectCompaction.skipFiles}</p>
      <button type="button" autofocus onClick={() => dialog?.close()}>
        {text.continue}
      </button>
    </dialog>
  );
}
