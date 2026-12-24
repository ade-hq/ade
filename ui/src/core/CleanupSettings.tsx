// «Уборка рабочих папок задач» (core-ipc 4.4.9): the computer's mode in
// «Папка проектов» and a project's own in its settings. Only the person at the
// computer changes them; a paired phone reads them.
import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import { CoreNotReady } from "../data/core-source";
import type { CoreActions } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Worktrees_CleanupMode } from "../ipc/wire.generated";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { language, strings } from "../strings";
import { createAction, createAnswerView, ErrorMessage } from "./parts";
import {
  cleanupElsewhere,
  settingText,
  takesAutomaticCleanup,
} from "./settings-registry";
import "./cleanup-settings.css";

type ProjectMode = Worktrees_CleanupMode | "inherit";

/** What the core has saved; a setting that it does not know is left out. */
interface Saved {
  computer?: Worktrees_CleanupMode | undefined;
  project?: ProjectMode | undefined;
  days?: number | undefined;
  /** Whether this core takes the automatic mode. */
  automatic: boolean;
}

const text = strings.core.cleanup;
const computerSetting = "worktree_cleanup";
const projectSetting = "worktree_cleanup_project";
const daysSetting = "worktree_cleanup_days";
const mostDays = 90;

const modes = ["off", "suggest", "automatic"] as const;
const asMode = (value: unknown) => modes.find((mode) => mode === value);

function modeOptions(
  automatic: boolean,
): DropdownOption<Worktrees_CleanupMode>[] {
  return modes.map((value) => ({
    value,
    label: text.modes[value],
    ...(value === "suggest" ? { hint: text.suggestHint } : {}),
    ...(value !== "automatic"
      ? {}
      : automatic
        ? { hint: text.automaticHint }
        : { disabled: true, hint: cleanupElsewhere?.[language()] ?? "" }),
  }));
}

async function readSaved(
  client: CoreClient,
  projectId: string | undefined,
): Promise<Saved> {
  const read = (id: string, project_id?: string) =>
    client.request("settings.get", project_id ? { id, project_id } : { id });
  const [computer, own] = await Promise.all([
    read(computerSetting),
    projectId ? read(projectSetting, projectId) : undefined,
  ]);
  const automatic = takesAutomaticCleanup(computer);
  const days = automatic ? (await read(daysSetting)).value : undefined;
  return {
    computer: asMode(computer.value),
    project: own?.value === "inherit" ? "inherit" : asMode(own?.value),
    days: typeof days === "number" ? days : undefined,
    automatic,
  };
}

/**
 * An older core's answer: it has no such setting, no such request, or none of it
 * for a phone. Any other refusal may pass: the core starts, its window closes.
 */
const unknownToCore = (error: unknown) =>
  error instanceof CoreError &&
  (error.code === "unsupported" ||
    error.code === "permission_denied" ||
    (error.code === "not_found" && error.payload.details.kind === "setting"));

/** The saved values, read again while they are on screen, and their change. */
function createSaved(props: {
  core: CoreActions;
  projectId?: string;
  open?: boolean;
}) {
  const action = createAction(props.core);
  const [saved, setSaved] = createSignal<Saved>(
    { automatic: false },
    // The same values read again must not draw an open list anew.
    {
      equals: (before, after) =>
        before.computer === after.computer &&
        before.project === after.project &&
        before.days === after.days &&
        before.automatic === after.automatic,
    },
  );
  // A read that began before a change must not bring the old value back.
  let changes = 0;
  // A notice that changes neither the client nor the project starts no new reading.
  const reader = createMemo(() =>
    props.open === false ? undefined : props.core.terminalClient(),
  );
  const project = createMemo(() => props.projectId);
  createEffect(
    () => ({ client: reader(), projectId: project() }),
    ({ client, projectId }) => {
      if (!client) return;
      let active = true;
      let reading = false;
      const read = async () => {
        if (reading) return;
        reading = true;
        const began = changes;
        try {
          const next = await readSaved(client, projectId);
          if (active && began === changes) setSaved(next);
        } catch (error) {
          if (unknownToCore(error)) clearInterval(timer);
        } finally {
          reading = false;
        }
      };
      const timer = setInterval(() => void read(), 2000);
      void read();
      return () => {
        active = false;
        clearInterval(timer);
      };
    },
  );
  const answer = createAnswerView(action.error, action.running);
  const change = (id: string, value: string | number, next: Partial<Saved>) => {
    answer.pressed(id);
    void action.run(async () => {
      const client = props.core.terminalClient();
      if (!client) throw new CoreNotReady("disconnected");
      changes += 1;
      try {
        await client.request("settings.set", {
          id,
          value,
          ...(props.projectId ? { project_id: props.projectId } : {}),
        });
        setSaved((before) => ({ ...before, ...next }));
      } finally {
        changes += 1;
      }
    }, "shown");
  };
  return {
    saved,
    action,
    change,
    /** Why the setting `id` was not saved, right under it. */
    refusal: (id: string) => (
      <Show when={answer.at(id) && action.error()}>
        {(error) => <ErrorMessage error={error()} plain place={answer.place} />}
      </Show>
    ),
    live: () => props.core.connection().state === "live",
    /** The guard of all three is `owner_only`. */
    owner: () =>
      props.core.terminalClient()?.welcome.principal.kind === "owner",
  };
}

/** For «Папка проектов». */
export function CleanupSettings(props: { core: CoreActions }) {
  const { saved, action, change, refusal, live, owner } = createSaved(props);
  const daysId = createUniqueId();
  const daysHint = createUniqueId();
  return (
    <Show when={saved().computer}>
      {(mode) => (
        <div class="settings-group cleanup-settings">
          <div class="settings-row">
            <span class="settings-row-text">
              <span>{settingText(computerSetting, "label")}</span>
              <span class="muted">
                {settingText(computerSetting, "description")}
              </span>
            </span>
            <Show
              when={owner()}
              fallback={<output>{text.onComputer(text.modes[mode()])}</output>}
            >
              <Dropdown
                label={settingText(computerSetting, "label")}
                value={mode()}
                disabled={!live()}
                busy={action.running()}
                options={modeOptions(saved().automatic)}
                onChange={(computer) => {
                  if (computer !== mode())
                    change(computerSetting, computer, { computer });
                }}
              />
            </Show>
          </div>
          {refusal(computerSetting)}
          {/* Only the automatic cleanup waits, so it has them beside it. */}
          <Show when={saved().days !== undefined}>
            <form
              class="settings-row settings-field"
              onSubmit={(event) => {
                event.preventDefault();
                const field = event.currentTarget.elements.namedItem("days");
                if (!(field instanceof HTMLInputElement)) return;
                const days = field.valueAsNumber;
                if (Number.isInteger(days) && days >= 0 && days <= mostDays)
                  change(daysSetting, days, { days });
              }}
            >
              <span class="settings-row-text">
                <label for={daysId}>{settingText(daysSetting, "label")}</label>
                <span id={daysHint} class="muted">
                  {settingText(daysSetting, "description")}
                </span>
              </span>
              <Show
                when={owner()}
                fallback={
                  <output>{text.onComputer(String(saved().days))}</output>
                }
              >
                <span class="settings-field-control">
                  <input
                    id={daysId}
                    name="days"
                    type="number"
                    inputmode="numeric"
                    min={0}
                    max={mostDays}
                    step={1}
                    required
                    autocomplete="off"
                    aria-describedby={daysHint}
                    value={saved().days}
                  />
                  <button
                    type="submit"
                    class="ov-button"
                    disabled={action.running() || !live()}
                  >
                    {strings.overview.settings.historySave}
                  </button>
                </span>
              </Show>
            </form>
          </Show>
          {refusal(daysSetting)}
        </div>
      )}
    </Show>
  );
}

/** For a project's settings: its own mode, or the computer's. */
export function ProjectCleanupSettings(props: {
  core: CoreActions;
  projectId: string;
  open: boolean;
}) {
  const { saved, action, change, refusal, live, owner } = createSaved(props);
  const titleId = createUniqueId();
  const daysId = createUniqueId();
  /** On a phone, in place of the list. */
  const read = (mode: {
    project: ProjectMode;
    computer: Worktrees_CleanupMode;
  }) =>
    mode.project === "inherit"
      ? text.inheritOnComputer(text.modes[mode.computer])
      : text.onComputer(text.modes[mode.project]);
  const shown = () => {
    const { computer, project } = saved();
    return computer && project ? { computer, project } : undefined;
  };
  /** The days, while the mode that holds here is the automatic one. */
  const days = () => {
    const { computer, project, days } = saved();
    const mode = project === "inherit" ? computer : project;
    return mode === "automatic" ? days : undefined;
  };
  return (
    <Show when={shown()}>
      {(mode) => (
        <section
          class="settings-section cleanup-settings"
          aria-labelledby={titleId}
        >
          <h4 id={titleId}>{settingText(projectSetting, "label")}</h4>
          <div class="settings-group">
            <div class="settings-row">
              <span class="settings-row-text">
                <span class="muted">
                  {settingText(computerSetting, "description")}
                </span>
              </span>
              <Show
                when={owner()}
                fallback={
                  <output aria-labelledby={titleId}>{read(mode())}</output>
                }
              >
                <Dropdown<ProjectMode>
                  label={settingText(projectSetting, "label")}
                  value={mode().project}
                  disabled={!live()}
                  busy={action.running()}
                  options={[
                    {
                      value: "inherit",
                      label: text.inherit(text.modes[mode().computer]),
                    },
                    ...modeOptions(saved().automatic),
                  ]}
                  onChange={(project) => {
                    if (project !== mode().project)
                      change(projectSetting, project, { project });
                  }}
                />
              </Show>
            </div>
            {refusal(projectSetting)}
            <Show when={days() !== undefined}>
              <div class="settings-row">
                <span class="settings-row-text">
                  <span id={daysId}>{settingText(daysSetting, "label")}</span>
                  <span class="muted">{text.daysPlace}</span>
                </span>
                <output aria-labelledby={daysId}>{days()}</output>
              </div>
            </Show>
          </div>
        </section>
      )}
    </Show>
  );
}
