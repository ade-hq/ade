// «Настройки → Навыки и MCP» (homes.md 2.5, S11-f): the first-run screen
// until it is answered, then the catalogue. Every group starts collapsed with
// a one-line summary: what was found of his Rulesync and Basic Memory with the
// layer's state, each account folder's state (its revision and layer status
// open on tap), each skill and each rule with its own switch and his own
// items listed «из вашего Rulesync», and memory's default with each MCP
// server, «По проектам» or «Везде».
import { For, Show, createSignal } from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { settingText } from "../core/settings-registry";
import { demoCatalogue, type CatalogueSource } from "./demo";
import { FirstRun } from "./FirstRun";
import { LayerDialog, type OpenLayer } from "./LayerDialog";
import {
  homeCounts,
  ownerHomes,
  ownerMemoryOffered,
  places,
  shadowed,
  type CatalogueItem,
  type CatalogueServer,
  type ItemKind,
  type MemoryMode,
  type Place,
} from "./model";
import { Entry, FoundRows, HomeCounts, HomeRow, Section } from "./parts";

const text = strings.catalogue;

function SwitchInput(props: {
  label: string;
  checked: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <input
      type="checkbox"
      role="switch"
      aria-label={props.label}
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
  const homes = ownerHomes(source.state, server.name);
  if (homes.length > 0) parts.push(text.servers.ownWins(homes.join(", ")));
  return parts.join(" ");
}

function ServerRow(props: {
  source: CatalogueSource;
  server: CatalogueServer;
}) {
  const actions = () => props.source.actions;
  return (
    <div data-server={props.server.name}>
      <Entry
        name={<span translate="no">{props.server.name}</span>}
        brief={text.servers.places[props.server.place]}
        end={
          <SwitchInput
            label={props.server.name}
            checked={props.server.on}
            onChange={(on) => actions().setServer(props.server.name, on)}
          />
        }
      >
        <p class="muted">{serverHint(props.source, props.server)}</p>
        <Dropdown<Place>
          label={text.servers.place(props.server.name)}
          value={props.server.place}
          options={places.map((place) => ({
            value: place,
            label: text.servers.places[place],
          }))}
          onChange={(place) => actions().setPlace(props.server.name, place)}
        />
      </Entry>
    </div>
  );
}

function ItemRow(props: { source: CatalogueSource; item: CatalogueItem }) {
  return (
    <div data-item={props.item.name} data-kind={props.item.kind}>
      <Entry
        name={<span translate="no">{props.item.name}</span>}
        end={
          <SwitchInput
            label={props.item.name}
            checked={props.item.on}
            onChange={(on) =>
              props.source.actions.setItem(props.item.kind, props.item.name, on)
            }
          />
        }
      >
        <p>{props.item.description}</p>
        <p class="muted catalogue-path">
          {text.items.file} <code translate="no">{props.item.path}</code>
        </p>
        <Show when={shadowed(props.source.state, props.item)}>
          <p class="muted" data-shadowed>
            {text.items.shadowed}
          </p>
        </Show>
      </Entry>
    </div>
  );
}

/** One kind of item: ADE's with a switch each, then his «из вашего Rulesync». */
function Items(props: { source: CatalogueSource; kind: ItemKind }) {
  const state = () => props.source.state;
  const items = () => state().items.filter((item) => item.kind === props.kind);
  const own = () =>
    state().found.items.filter((item) => item.kind === props.kind);
  return (
    <Section
      id={props.kind === "skill" ? "skills" : "rules"}
      title={props.kind === "skill" ? text.items.skills : text.items.rules}
      summary={text.items.summary(
        items().filter((item) => item.on).length,
        items().length,
        own().length,
      )}
    >
      <For each={items()}>
        {(item) => <ItemRow source={props.source} item={item} />}
      </For>
      <Show when={own().length > 0}>
        <div data-own-items={props.kind}>
          <Entry name={text.items.own(own().length)}>
            <p class="muted">{text.items.ownText}</p>
            <ul class="catalogue-own">
              <For each={own()}>
                {(item) => (
                  <li>
                    <span translate="no">{item.name}</span>{" "}
                    <span class="muted">{text.items.ownMark}</span>
                  </li>
                )}
              </For>
            </ul>
          </Entry>
        </div>
      </Show>
    </Section>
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
          label: text.setup.modes.owner,
          disabled: !offered(),
          hint: offered() ? undefined : text.setup.closed,
        },
        { value: "bundled", label: text.setup.modes.bundled },
      ]}
      onChange={(mode) => props.source.actions.chooseMemory(mode)}
    />
  );
}

function Catalogue(props: { source: CatalogueSource; openLayer: OpenLayer }) {
  const state = () => props.source.state;
  const actions = () => props.source.actions;
  const foundSummary = () => {
    const found = state().found;
    const layer = state().layer;
    const rulesync = found.rulesync
      ? [
          text.found.rulesync(found.rulesync.version),
          ...(layer ? [text.found.layerShort[layer.state]] : []),
        ].join(", ")
      : text.found.noRulesync;
    const mode = state().setup.memory;
    const memory = found.memory
      ? [
          text.found.memory(found.memory.version),
          ...(mode ? [text.found.memoryShort[mode]] : []),
        ].join(", ")
      : `${text.found.noMemory}, ${text.found.noMemoryShort}`;
    return `${rulesync} · ${memory}`;
  };
  const ownServers = () => {
    const byName = new Map<string, string[]>();
    for (const server of state().found.servers)
      byName.set(server.name, [
        ...(byName.get(server.name) ?? []),
        server.home,
      ]);
    return [...byName.entries()];
  };
  return (
    <div class="catalogue-sections">
      <Section id="found" title={text.found.title} summary={foundSummary()}>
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
      </Section>

      <Section
        id="homes"
        title={text.homes.title}
        summary={<HomeCounts counts={homeCounts(state().homes)} />}
      >
        <For each={state().homes}>
          {(home) => <HomeRow state={state()} home={home} />}
        </For>
      </Section>

      <Items source={props.source} kind="skill" />
      <Items source={props.source} kind="rule" />

      <Section
        id="servers"
        title={text.servers.title}
        summary={text.servers.summary(
          state().memory,
          state().servers.filter((server) => server.on).length,
          state().servers.length,
        )}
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
        <Show when={ownServers().length > 0}>
          <div data-own-servers>
            <Entry name={text.servers.own(ownServers().length)}>
              <p class="muted">{text.servers.ownText}</p>
              <ul class="catalogue-own">
                <For each={ownServers()}>
                  {([name, homes]) => (
                    <li>
                      <span translate="no">{name}</span>{" "}
                      <span class="muted">
                        {text.servers.ownHomes(homes.join(", "))}
                      </span>
                    </li>
                  )}
                </For>
              </ul>
            </Entry>
          </div>
        </Show>
      </Section>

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
    </div>
  );
}

export function CatalogueSettings() {
  const source = demoCatalogue();
  let openLayer: OpenLayer = () => undefined;
  const [justDone, setJustDone] = createSignal(false);
  return (
    <>
      <h3>{settingText("catalogue", "label")}</h3>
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
