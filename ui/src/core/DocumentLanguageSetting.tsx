import {
  createEffect,
  createSignal,
  createUniqueId,
  on,
  onCleanup,
  Show,
} from "solid-js";
import { CoreNotReady } from "../data/core-source";
import type { CoreActions } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";
import { answerLanguages, languageName } from "./answer-language";
import { createAction, ErrorMessage } from "./parts";
import { settingText } from "./settings-registry";

type Language = (typeof answerLanguages)[number];
type Choice = Language | "inherit";
type Saved = {
  projectId: string | undefined;
  computer: Language;
  value: Choice;
};

const computerSetting = "document_language";
const projectSetting = "project_document_language";
const asLanguage = (value: unknown) =>
  answerLanguages.find((code) => code === value);
const supported = (client: CoreClient) =>
  client.welcome.principal.kind === "owner" ||
  client.welcome.principal.kind === "phone";
const olderCore = (error: unknown) =>
  error instanceof CoreError &&
  (error.code === "unsupported" ||
    error.code === "permission_denied" ||
    (error.code === "not_found" && error.payload.details.kind === "setting"));

export function DocumentLanguageSetting(props: {
  core: CoreActions;
  projectId?: string;
  open?: boolean;
}) {
  const action = createAction(props.core);
  const hintId = createUniqueId();
  const [saved, setSaved] = createSignal<Saved>();
  const [readError, setReadError] = createSignal<unknown>();
  let revision = 0;
  const current = () => {
    const value = saved();
    return value?.projectId === props.projectId ? value : undefined;
  };
  const setting = () => (props.projectId ? projectSetting : computerSetting);
  const read = async (client: CoreClient, projectId: string | undefined) => {
    const [app, project] = await Promise.all([
      client.request("settings.get", { id: computerSetting }),
      projectId
        ? client.request("settings.get", {
            id: projectSetting,
            project_id: projectId,
          })
        : undefined,
    ]);
    const computer = asLanguage(app.value);
    const value = projectId
      ? project?.value === "inherit"
        ? "inherit"
        : asLanguage(project?.value)
      : computer;
    return computer && value
      ? ({ projectId, computer, value } satisfies Saved)
      : undefined;
  };
  createEffect(
    on(
      () =>
        [
          props.core.terminalClient(),
          props.projectId,
          props.open,
          action.running(),
        ] as const,
      ([client, projectId, open, saving]) => {
        if (!client || !supported(client) || open === false || saving) return;
        let active = true;
        const began = revision;
        void read(client, projectId).then(
          (next) => {
            if (!active || began !== revision) return;
            setReadError(undefined);
            setSaved(next);
          },
          (error: unknown) => {
            if (!active || began !== revision) return;
            if (olderCore(error)) setSaved(undefined);
            else setReadError(error);
          },
        );
        onCleanup(() => {
          active = false;
        });
      },
    ),
  );
  const options = (value: Saved): DropdownOption<Choice>[] => {
    const choices: DropdownOption<Choice>[] = answerLanguages.map((code) => ({
      value: code,
      label: languageName(code),
    }));
    if (value.projectId) {
      choices.unshift({
        value: "inherit",
        label: strings.documentLanguage.inherit(languageName(value.computer)),
      });
    }
    return choices;
  };
  const change = (value: Choice) => {
    const projectId = props.projectId;
    const id = setting();
    void action.run(async () => {
      const client = props.core.terminalClient();
      if (!client || !supported(client)) throw new CoreNotReady("disconnected");
      revision += 1;
      const stillHere = () =>
        props.core.terminalClient() === client && props.projectId === projectId;
      try {
        const result = await client.request("settings.set", {
          id,
          value,
          ...(projectId ? { project_id: projectId } : {}),
        });
        const acknowledged =
          result.value === "inherit" ? "inherit" : asLanguage(result.value);
        if (stillHere() && acknowledged) {
          setSaved(
            (before) =>
              before && {
                projectId,
                computer:
                  projectId || acknowledged === "inherit"
                    ? before.computer
                    : acknowledged,
                value: acknowledged,
              },
          );
        }
      } catch (error) {
        const confirmed = await read(client, projectId).catch(() => undefined);
        if (stillHere() && confirmed) setSaved(confirmed);
        throw error;
      } finally {
        revision += 1;
      }
    }, "shown");
  };
  return (
    <>
      <Show when={current()}>
        {(value) => (
          <div class="settings-row document-language-setting">
            <span class="settings-row-text">
              <span>{settingText(setting(), "label")}</span>
              <span class="muted" id={hintId}>
                {settingText(setting(), "description")}
                <br />
                {settingText(setting(), "effect")}
              </span>
            </span>
            <Dropdown
              label={settingText(setting(), "label")}
              value={value().value}
              options={options(value())}
              describedBy={hintId}
              busy={action.running()}
              disabled={props.core.connection().state !== "live"}
              onChange={change}
            />
          </div>
        )}
      </Show>
      <Show when={action.error() ?? readError()}>
        {(error) => <ErrorMessage error={error()} plain />}
      </Show>
    </>
  );
}
