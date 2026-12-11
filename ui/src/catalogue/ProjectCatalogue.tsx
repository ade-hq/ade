// The project's own «Навыки и MCP» choices on its «Настройки» tab (ADE-101
// mock, demo data only): memory and each MCP server follow the catalogue or
// the project's choice; skills and rules stay with the account folder.
import { For, Show } from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import {
  applyMarks,
  catalogue,
  choices as choiceList,
  effective,
  projectChoices,
  serverChoice,
  setProjectMemory,
  setProjectScope,
  setProjectServer,
  sharedWith,
  type Choice,
  type MemoryScope,
} from "./demo";
import "./catalogue.css";

const text = strings.catalogue.project;

function ChoiceRow(props: {
  name: string;
  hint: string;
  value: Choice;
  onChange: (choice: Choice) => void;
  code?: boolean;
}) {
  return (
    <div class="settings-row">
      <span class="settings-row-text">
        <span translate={props.code ? "no" : undefined}>{props.name}</span>
        <span class="muted">{props.hint}</span>
      </span>
      <div
        class="segmented"
        role="group"
        aria-label={text.choiceLabel(props.name)}
      >
        <For each={choiceList}>
          {(choice) => (
            <button
              type="button"
              aria-pressed={props.value === choice ? "true" : "false"}
              onClick={() => props.onChange(choice)}
            >
              {text.choices[choice]}
            </button>
          )}
        </For>
      </div>
    </div>
  );
}

/** The catalogue's address, keeping the demo dataset on screen. */
function catalogueHref(): string {
  const data = new URLSearchParams(location.search).get("data");
  const next = new URLSearchParams({
    section: "settings",
    settings: "catalogue",
  });
  if (data) next.set("data", data);
  return `?${next.toString()}`;
}

export function ProjectCatalogue(props: { projectKey: string }) {
  const current = () => projectChoices(props.projectKey);
  const marks = applyMarks(props.projectKey);
  const memoryOn = () => effective(current().memory, catalogue.memory);
  const sets = () => catalogue.skills.filter((set) => set.on).length;
  const rules = () => catalogue.rules.filter((set) => set.on).length;
  return (
    <fieldset class="settings-group catalogue-project">
      <legend>{text.title}</legend>
      <ChoiceRow
        name={text.memory}
        hint={`${text.memoryHint} ${text.memoryInherited(catalogue.memory)}.`}
        value={current().memory}
        onChange={(choice) => setProjectMemory(props.projectKey, choice)}
      />
      <Show when={memoryOn()}>
        <div class="settings-row">
          <span class="settings-row-text">{text.scope}</span>
          <Dropdown<MemoryScope>
            label={text.scope}
            value={current().scope}
            options={[
              { value: "own", label: text.scopeOwn },
              {
                value: "shared",
                label: text.scopeShared(sharedWith.join(", ")),
              },
            ]}
            onChange={(scope) => setProjectScope(props.projectKey, scope)}
          />
        </div>
      </Show>
      <For each={catalogue.servers}>
        {(server) => (
          <ChoiceRow
            name={server.id}
            code
            hint={text.inherited(server.on)}
            value={serverChoice(props.projectKey, server.id)}
            onChange={(choice) =>
              setProjectServer(props.projectKey, server.id, choice)
            }
          />
        )}
      </For>
      <div class="settings-row">
        <span class="settings-row-text">
          <span>{text.skills}</span>
          <span class="muted">{text.skillsText(sets(), rules())}</span>
        </span>
        <a href={catalogueHref()}>{text.openCatalogue}</a>
      </div>
      <p class="muted settings-hint" role="status">
        {marks.stale().length > 0
          ? text.stale(marks.stale().join(", "))
          : text.fresh}
      </p>
    </fieldset>
  );
}
