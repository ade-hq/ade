// Pieces the «Навыки и MCP» screens share: a titled group of settings rows,
// the three-way project choice, what 1.3 found, and one account folder's
// status (its revision, its layer and its waiting or paused state).
import { For, Show, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { strings } from "../strings";
import {
  choices as choiceList,
  homeFacts,
  shortRevision,
  type CatalogueState,
  type Choice,
  type Home,
  type HomeFacts,
} from "./model";
import "./catalogue.css";

const text = strings.catalogue;

export function Group(props: {
  title: string;
  children: JSX.Element;
  note?: string;
}) {
  const id = createUniqueId();
  return (
    <section class="catalogue-group" aria-labelledby={id}>
      <h4 id={id}>{props.title}</h4>
      <div class="settings-group">{props.children}</div>
      <Show when={props.note}>
        {(note) => <p class="muted catalogue-note">{note()}</p>}
      </Show>
    </section>
  );
}

export function Fact(props: {
  title: string;
  detail?: string;
  children?: JSX.Element;
  code?: boolean;
}) {
  return (
    <div class="settings-row">
      <span class="settings-row-text">
        <span translate={props.code ? "no" : undefined}>{props.title}</span>
        <Show when={props.detail}>
          {(detail) => <span class="muted">{detail()}</span>}
        </Show>
      </span>
      {props.children}
    </div>
  );
}

/** «Как в каталоге / Вкл / Выкл» for memory or one server. */
export function ChoiceButtons(props: {
  name: string;
  value: Choice;
  onChange: (choice: Choice) => void;
}) {
  return (
    <div
      class="segmented"
      role="group"
      aria-label={text.project.choiceLabel(props.name)}
    >
      <For each={choiceList}>
        {(choice) => (
          <button
            type="button"
            aria-pressed={props.value === choice ? "true" : "false"}
            data-choice={choice}
            onClick={() => props.onChange(choice)}
          >
            {text.project.choices[choice]}
          </button>
        )}
      </For>
    </div>
  );
}

/** What 1.3 found: his Rulesync, his Basic Memory and his own memory servers. */
export function FoundRows(props: {
  state: CatalogueState;
  /** The layer's status and its button, in the catalogue. */
  layer?: JSX.Element;
  memory?: JSX.Element;
}) {
  const found = () => props.state.found;
  const memoryServers = () => {
    const byName = new Map<string, string[]>();
    for (const server of found().servers.filter((own) => own.memory))
      byName.set(server.name, [
        ...(byName.get(server.name) ?? []),
        server.home,
      ]);
    return [...byName.entries()];
  };
  return (
    <>
      <Show
        when={found().rulesync}
        fallback={
          <Fact
            title={text.found.noRulesync}
            detail={text.found.noRulesyncText}
          />
        }
      >
        {(rulesync) => (
          <div class="settings-row" data-found="rulesync">
            <span class="settings-row-text">
              <span>{text.found.rulesync(rulesync().version)}</span>
              <span class="muted catalogue-path">
                {text.found.rulesyncText(
                  rulesync().source,
                  rulesync().homes.join(", "),
                )}
              </span>
            </span>
            {props.layer}
          </div>
        )}
      </Show>
      <Show
        when={found().memory}
        fallback={
          <Fact title={text.found.noMemory} detail={text.found.noMemoryText}>
            {props.memory}
          </Fact>
        }
      >
        {(memory) => (
          <div class="settings-row" data-found="memory">
            <span class="settings-row-text">
              <span>{text.found.memory(memory().version)}</span>
              <span class="muted catalogue-path">
                {text.found.memoryText(
                  memory().config_dir,
                  memory().projects.length,
                )}
              </span>
              <Show when={!memory().verified}>
                <span class="muted">{text.found.unverified}</span>
              </Show>
            </span>
            {props.memory}
          </div>
        )}
      </Show>
      <For each={memoryServers()}>
        {([name, homes]) => (
          <div class="settings-row" data-own-server={name}>
            <span class="settings-row-text">
              <span translate="no">
                {text.found.ownServer(name, homes.join(", "))}
              </span>
              <span class="muted">{text.found.ownServerText}</span>
            </span>
          </div>
        )}
      </For>
    </>
  );
}

function revisionText(facts: HomeFacts): string {
  const revision = facts.revision;
  switch (revision.kind) {
    case "none":
      return text.homes.noRevision;
    case "no_layer":
      return text.homes.noLayer;
    case "current":
      return text.homes.current(shortRevision(revision.revision));
    case "older":
      return text.homes.older(
        shortRevision(revision.revision),
        shortRevision(revision.current),
      );
  }
}

function layerText(facts: HomeFacts): string {
  const layer = facts.layer;
  switch (layer.kind) {
    case "not_needed":
      return text.homes.layerNotNeeded;
    case "off":
      return text.homes.layerOff;
    case "check": {
      const check = layer.check;
      if (check.present === layer.total && layer.total > 0)
        return text.homes.layerAll(layer.total);
      const parts = [text.homes.layerPresent(check.present, layer.total)];
      if (check.missing > 0) parts.push(text.homes.layerMissing(check.missing));
      if (check.changed > 0) parts.push(text.homes.layerChanged(check.changed));
      if (check.unverified > 0)
        parts.push(text.homes.layerUnverified(check.unverified));
      return parts.join(", ");
    }
  }
}

function stateText(facts: HomeFacts): string {
  const state = facts.state;
  if (state.kind === "external") return text.homes.external;
  const projection = state.projection;
  switch (projection.state) {
    case "ok":
      return text.homes.ok;
    case "never":
      return text.homes.never;
    case "waiting":
      return text.homes.waiting(state.running);
    case "paused": {
      const path = projection.paths[0];
      return path ? text.homes.paused(path) : text.homes.pausedNoPath;
    }
    case "failed":
      return text.homes.failed;
  }
}

/** One account folder: its revision, its layer status, its waiting or paused state. */
export function HomeRow(props: { state: CatalogueState; home: Home }) {
  const facts = () => homeFacts(props.state, props.home);
  const tone = () => {
    const state = facts().state;
    if (state.kind !== "ade") return undefined;
    const name = state.projection.state;
    return name === "paused" || name === "failed"
      ? "alert"
      : name === "waiting"
        ? "wait"
        : undefined;
  };
  return (
    <div
      class="catalogue-home"
      data-home={props.home.id}
      data-state={
        props.home.kind === "ade" ? props.home.projection.state : "external"
      }
    >
      <span class="catalogue-home-name" translate="no">
        <ClientName client={props.home.client}>{props.home.name}</ClientName>
      </span>
      <dl class="catalogue-home-facts">
        <div>
          <dt>{text.homes.revision}</dt>
          <dd translate="no">{revisionText(facts())}</dd>
        </div>
        <div>
          <dt>{text.homes.layer}</dt>
          <dd>{layerText(facts())}</dd>
        </div>
        <div data-tone={tone()}>
          <dt>{text.homes.state}</dt>
          <dd>{stateText(facts())}</dd>
        </div>
      </dl>
    </div>
  );
}
