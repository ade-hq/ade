// The project's «Навыки и MCP» on its «Настройки» tab (homes.md 2.5, S11-f):
// memory and each catalogue server «По проектам» have «Как в каталоге / Вкл /
// Выкл»; the effective value is the project's choice, else the catalogue's.
// A server his own folder already has shows «из вашей папки» and no switch.
// Skills and rules stay with the account folder. Turning memory on in his
// Basic Memory first shows the command, the folder and what it writes (4.2).
import { For, Show, createSignal, createUniqueId } from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { demoCatalogue, type CatalogueSource } from "./demo";
import {
  memoryPlan,
  projectChoices,
  projectMemory,
  projectServers,
  type Choice,
  type MemoryPlan,
  type ProjectChoices,
} from "./model";
import { ChoiceButtons } from "./parts";
import "./catalogue.css";

const text = strings.catalogue.project;

function ConsentDialog(props: {
  plan: MemoryPlan | null;
  ownServers: string;
  projectRoot: boolean;
  bind: (open: () => void) => void;
  onConfirm: (plan: MemoryPlan) => void;
}) {
  const titleId = createUniqueId();
  const words = strings.catalogue.consent;
  let dialog: HTMLDialogElement | undefined;
  let opener: Element | null = null;
  props.bind(() => {
    opener = document.activeElement;
    dialog?.showModal();
  });
  return (
    <dialog
      class="team-dialog catalogue-dialog"
      aria-labelledby={titleId}
      data-memory-consent
      ref={(element) => (dialog = element)}
      onClose={() => {
        const back = opener;
        opener = null;
        if (back instanceof HTMLElement && back.isConnected) back.focus();
      }}
    >
      <Show when={props.plan}>
        {(plan) => (
          <div class="team-dialog-body catalogue-dialog-body">
            <h4 id={titleId}>{words.title}</h4>
            <p>{words.text}</p>
            <pre translate="no">{plan().command}</pre>
            <div class="catalogue-file">
              <span class="muted">{words.folder}</span>
              <code translate="no">{plan().folder}</code>
              <Show when={props.projectRoot}>
                <span class="muted">{words.projectRoot}</span>
              </Show>
            </div>
            <p class="team-dialog-note">{words.writes}</p>
            <Show when={props.ownServers}>
              <p class="team-dialog-note">
                {text.ownServers(props.ownServers)}
              </p>
            </Show>
            <div class="team-dialog-actions">
              <button
                type="button"
                class="quiet"
                onClick={() => dialog?.close()}
              >
                {words.cancel}
              </button>
              <button
                type="button"
                class="team-confirm"
                onClick={() => {
                  props.onConfirm(plan());
                  dialog?.close();
                }}
              >
                {words.confirm}
              </button>
            </div>
          </div>
        )}
      </Show>
    </dialog>
  );
}

export function ProjectCatalogue(props: {
  projectKey: string;
  projectId: string;
  source?: CatalogueSource;
}) {
  const source = props.source ?? demoCatalogue();
  const state = () => source.state;
  const actions = () => source.actions;
  const current = (): ProjectChoices =>
    projectChoices(state(), props.projectKey);
  const memoryOn = () => projectMemory(state(), props.projectKey);
  const servers = () => projectServers(state(), props.projectKey);
  const ownMemory = () =>
    [
      ...new Set(
        state()
          .found.servers.filter((server) => server.memory)
          .map((server) => server.name),
      ),
    ].join(", ");
  const owner = () => state().setup.memory === "owner";
  const needsConsent = () => owner() && current().memory_project === null;
  const plan = () => memoryPlan(state(), props.projectKey, props.projectId);
  /** The choice the consent dialog is about. */
  const [pending, setPending] = createSignal<Choice>("on");
  let openConsent: () => void = () => undefined;

  const chooseMemory = (choice: Choice) => {
    const turnsOn = choice === "on" || (choice === "inherit" && state().memory);
    if (turnsOn && needsConsent()) {
      setPending(choice);
      openConsent();
      return;
    }
    actions().setProjectMemory(props.projectKey, choice);
  };

  const where = () => {
    const mode = state().setup.memory;
    if (mode === "bundled") return text.bundled;
    if (mode === "owner")
      return current().memory_project
        ? text.owner(current().memory_project!)
        : text.ownerPending;
    return text.whereUnset;
  };

  return (
    <fieldset
      class="settings-group catalogue-project"
      data-project-catalogue={props.projectKey}
    >
      <legend>{text.title}</legend>
      <div class="settings-row" data-project-memory>
        <span class="settings-row-text">
          <span>{text.memory}</span>
          <span class="muted" data-effective={memoryOn() ? "on" : "off"}>
            {text.memoryNow(
              memoryOn(),
              current().memory === "inherit",
              state().memory,
            )}
            <Show when={ownMemory()}> {text.ownServers(ownMemory())}</Show>
          </span>
        </span>
        <ChoiceButtons
          name={text.memory}
          value={current().memory}
          onChange={chooseMemory}
        />
      </div>
      <Show when={memoryOn()}>
        <div class="settings-row" data-memory-where>
          <span class="settings-row-text">
            <span>{text.where}</span>
            <span class="muted" translate="no">
              {where()}
            </span>
          </span>
          <Show when={needsConsent()}>
            <button
              type="button"
              onClick={() => {
                setPending(current().memory);
                openConsent();
              }}
            >
              {strings.catalogue.consent.confirm}
            </button>
          </Show>
        </div>
        <Show when={state().shared}>
          {(shared) => (
            <div class="settings-row">
              <span class="settings-row-text">{text.scope}</span>
              <Dropdown<ProjectChoices["scope"]>
                label={text.scope}
                value={current().scope}
                options={[
                  { value: "own", label: text.scopeOwn },
                  {
                    value: "shared",
                    label: text.scopeShared(
                      shared().name,
                      shared().projects.join(", "),
                    ),
                  },
                ]}
                onChange={(scope) =>
                  actions().setProjectScope(props.projectKey, scope)
                }
              />
            </div>
          )}
        </Show>
      </Show>
      <For each={servers().perProject}>
        {(row) => (
          <div class="settings-row" data-project-server={row.server.name}>
            <span class="settings-row-text">
              <span translate="no">{row.server.name}</span>
              <Show
                when={row.owner}
                fallback={
                  <span class="muted" data-effective={row.on ? "on" : "off"}>
                    {text.serverNow(
                      row.on,
                      row.choice === "inherit",
                      row.server.on,
                    )}
                  </span>
                }
              >
                {(home) => (
                  <span class="muted" data-effective="owner">
                    {text.fromYours(home())}
                  </span>
                )}
              </Show>
            </span>
            <Show when={!row.owner}>
              <ChoiceButtons
                name={row.server.name}
                value={row.choice}
                onChange={(choice) =>
                  actions().setProjectServer(
                    props.projectKey,
                    row.server.name,
                    choice,
                  )
                }
              />
            </Show>
          </div>
        )}
      </For>
      <Show when={servers().everywhere.length > 0}>
        <p class="muted settings-hint" translate="no" data-everywhere>
          {text.everywhere(servers().everywhere.join(", "))}
        </p>
      </Show>
      <div class="settings-row">
        <span class="settings-row-text">
          <span>{text.skills}</span>
          <span class="muted">
            {text.skillsText(state().sets.filter((set) => set.on).length)}
          </span>
        </span>
        <a
          href={settingsHref("catalogue")}
          onClick={(event) => followInApp(event, settingsHref("catalogue"))}
        >
          {text.openCatalogue}
        </a>
      </div>
      <p class="muted settings-hint">{text.apply}</p>
      <ConsentDialog
        plan={plan()}
        ownServers={ownMemory()}
        projectRoot={Boolean(state().found.memory?.project_root)}
        bind={(open) => (openConsent = open)}
        onConfirm={(confirmed) => {
          actions().registerMemory(props.projectKey, confirmed.name);
          actions().setProjectMemory(props.projectKey, pending());
        }}
      />
    </fieldset>
  );
}
