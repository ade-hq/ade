// «Настройки → Навыки и MCP» (homes.md 2.5, S11-f): the first-run screen
// until it is answered, then the catalogue. One switch per skill set, rule set
// and MCP server, each server «По проектам» or «Везде», memory's default, what
// was found of his Rulesync and Basic Memory with the layer's state, and each
// account folder's revision, layer status and waiting or paused state.
import { For, Show, createSignal, createUniqueId } from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { demoCatalogue, type CatalogueSource } from "./demo";
import { FirstRun } from "./FirstRun";
import { LayerDialog, type OpenLayer } from "./LayerDialog";
import {
  ownerMemoryOffered,
  places,
  type CatalogueServer,
  type MemoryMode,
  type Place,
} from "./model";
import { Group, FoundRows, HomeRow } from "./parts";

const text = strings.catalogue;

function SwitchInput(props: {
  label: string;
  checked: boolean;
  onChange: (on: boolean) => void;
  describedBy?: string;
}) {
  return (
    <input
      type="checkbox"
      role="switch"
      aria-label={props.label}
      aria-describedby={props.describedBy}
      checked={props.checked}
      onChange={(event) => props.onChange(event.currentTarget.checked)}
    />
  );
}

function serverHint(source: CatalogueSource, server: CatalogueServer): string {
  const base =
    server.place === "projects"
      ? server.on
        ? text.servers.projectsOn
        : text.servers.projectsOff
      : server.on
        ? text.servers.everywhereOn
        : text.servers.everywhereOff;
  const parts = [base];
  if (server.codex_oauth && server.place === "projects")
    parts.push(text.servers.codexOauth);
  const own = source.state.found.servers.find(
    (item) => item.name === server.name,
  );
  if (own) parts.push(text.servers.ownWins(own.home));
  return parts.join(" ");
}

function ServerRow(props: {
  source: CatalogueSource;
  server: CatalogueServer;
}) {
  const hintId = createUniqueId();
  const actions = () => props.source.actions;
  return (
    <div class="settings-row catalogue-server" data-server={props.server.name}>
      <span class="settings-row-text">
        <span translate="no">{props.server.name}</span>
        <span class="muted" id={hintId}>
          {serverHint(props.source, props.server)}
        </span>
      </span>
      <Dropdown<Place>
        label={text.servers.place(props.server.name)}
        value={props.server.place}
        options={places.map((place) => ({
          value: place,
          label: text.servers.places[place],
        }))}
        onChange={(place) => actions().setPlace(props.server.name, place)}
      />
      <SwitchInput
        label={props.server.name}
        describedBy={hintId}
        checked={props.server.on}
        onChange={(on) => actions().setServer(props.server.name, on)}
      />
    </div>
  );
}

function MemoryModeSwitch(props: { source: CatalogueSource }) {
  const offered = () => ownerMemoryOffered(props.source.state.found);
  return (
    <Dropdown<MemoryMode>
      label={text.setup.memoryTitle}
      value={props.source.state.setup.memory ?? "bundled"}
      options={[
        {
          value: "owner",
          label: text.setup.memory.owner.title,
          disabled: !offered(),
          hint: offered() ? undefined : text.setup.closed,
        },
        { value: "bundled", label: text.setup.memory.bundled.title },
      ]}
      onChange={(mode) => props.source.actions.chooseMemory(mode)}
    />
  );
}

function Catalogue(props: { source: CatalogueSource; openLayer: OpenLayer }) {
  const state = () => props.source.state;
  const actions = () => props.source.actions;
  const skills = () => state().sets.filter((set) => set.kind === "skills");
  const rules = () => state().sets.filter((set) => set.kind === "rules");
  const own = () => state().found.own;
  const hasOwn = () => state().found.rulesync !== null;
  return (
    <>
      <Group title={text.found.title}>
        <FoundRows
          state={state()}
          layer={
            <Show when={state().layer}>
              {(layer) => (
                <span class="catalogue-layer">
                  <span class="muted" data-layer-state={layer().state}>
                    {text.layer.state[layer().state]}
                  </span>
                  <button
                    type="button"
                    data-open-layer
                    onClick={() => props.openLayer()}
                  >
                    {text.layer.open}
                  </button>
                </span>
              )}
            </Show>
          }
          memory={<MemoryModeSwitch source={props.source} />}
        />
      </Group>

      <Group
        title={text.sets.title}
        note={hasOwn() ? text.sets.own(own().skills, own().rules) : undefined}
      >
        <For each={[...skills(), ...rules()]}>
          {(set) => (
            <label class="settings-switch" data-set={set.id}>
              <span class="settings-switch-text">
                <span>{set.name}</span>
                <span class="muted">
                  {set.kind === "skills"
                    ? text.sets.skills(set.count)
                    : text.sets.rules(set.count)}
                </span>
              </span>
              <input
                type="checkbox"
                role="switch"
                checked={set.on}
                onChange={(event) =>
                  actions().setSet(set.id, event.currentTarget.checked)
                }
              />
            </label>
          )}
        </For>
      </Group>

      <Group
        title={text.servers.title}
        note={hasOwn() ? text.servers.own(own().servers) : undefined}
      >
        <label class="settings-switch" data-memory-default>
          <span class="settings-switch-text">
            <span>{text.servers.memory}</span>
            <span class="muted">{text.servers.memoryHint}</span>
          </span>
          <input
            type="checkbox"
            role="switch"
            checked={state().memory}
            onChange={(event) =>
              actions().setMemoryDefault(event.currentTarget.checked)
            }
          />
        </label>
        <For each={state().servers}>
          {(server) => <ServerRow source={props.source} server={server} />}
        </For>
      </Group>

      <Group title={text.homes.title}>
        <For each={state().homes}>
          {(home) => <HomeRow state={state()} home={home} />}
        </For>
      </Group>
      <div class="catalogue-actions">
        <button
          type="button"
          class="quiet"
          data-reopen-setup
          onClick={() => actions().reopenSetup()}
        >
          {text.setup.again}
        </button>
      </div>
    </>
  );
}

export function CatalogueSettings() {
  const source = demoCatalogue();
  let openLayer: OpenLayer = () => undefined;
  const [justDone, setJustDone] = createSignal(false);
  return (
    <>
      <h3>{text.title}</h3>
      <p class="muted catalogue-intro">
        {text.intro} {text.demo}
      </p>
      <Show
        when={source.state.setup.done}
        fallback={
          <>
            <h4 class="catalogue-step-title">{text.setup.title}</h4>
            <FirstRun
              source={source}
              openLayer={(then) => openLayer(then)}
              onDone={() => setJustDone(true)}
            />
          </>
        }
      >
        <Show when={justDone()}>
          <p class="catalogue-done" role="status">
            {text.setup.finished}
          </p>
        </Show>
        <Catalogue source={source} openLayer={(then) => openLayer(then)} />
      </Show>
      <LayerDialog source={source} bind={(open) => (openLayer = open)} />
    </>
  );
}
