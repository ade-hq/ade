// Pieces the «Навыки и MCP» screens share: a titled group of settings rows,
// a group that starts collapsed with a one-line summary, a row that opens its
// details on tap, the three-way project choice, what 1.3 found, and one
// account folder's status (its state on its line; its revision, its layer and
// the full state under it).
import { For, Show, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { ChevronRight } from "../shell/icons";
import { strings } from "../strings";
import {
  choices as choiceList,
  homeChip,
  homeFacts,
  shortRevision,
  type CatalogueState,
  type Choice,
  type Home,
  type HomeChip,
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

/**
 * A group that starts collapsed: its title and a one-line summary open it,
 * so the page stays short on a phone, as the task asks.
 */
export function Section(props: {
  id: string;
  title: string;
  summary: JSX.Element;
  children: JSX.Element;
  note?: string;
}) {
  const [open, setOpen] = createSignal(false);
  const bodyId = createUniqueId();
  return (
    <section class="catalogue-section" data-section={props.id}>
      <h4>
        <Toggle
          open={open()}
          controls={bodyId}
          onToggle={() => setOpen(!open())}
        >
          <span class="catalogue-toggle-text">
            <span class="catalogue-section-title">{props.title}</span>
            <span class="muted catalogue-summary">{props.summary}</span>
          </span>
        </Toggle>
      </h4>
      <div id={bodyId} class="catalogue-section-body" hidden={!open()}>
        <div class="settings-group">{props.children}</div>
        <Show when={props.note}>
          {(note) => <p class="muted catalogue-note">{note()}</p>}
        </Show>
      </div>
    </section>
  );
}

/**
 * Opens a modal dialog at its top with focus on its title. Left to the
 * browser, focus goes to the first control, an action at the bottom on a
 * phone, and the dialog scrolls to it, so the owner would see the approval
 * before the command and folder he approves (homes.md 1.5 and 4.2). WebKit can
 * scroll to the focused control a frame later, so the top is set once more
 * then, unless focus has moved on.
 */
export function openAtTop(dialog: HTMLDialogElement) {
  dialog.showModal();
  const title = dialog.querySelector<HTMLElement>("[data-dialog-title]");
  dialog.scrollTop = 0;
  title?.focus({ preventScroll: true });
  requestAnimationFrame(() => {
    if (dialog.open && document.activeElement === title) dialog.scrollTop = 0;
  });
}

/** The button that opens a group or a row: a chevron that turns when open. */
export function Toggle(props: {
  open: boolean;
  controls: string;
  onToggle: () => void;
  children: JSX.Element;
}) {
  return (
    <button
      type="button"
      class="catalogue-toggle"
      aria-expanded={props.open ? "true" : "false"}
      aria-controls={props.controls}
      onClick={() => props.onToggle()}
    >
      <ChevronRight />
      {props.children}
    </button>
  );
}

/** A row with its name and a control on one line and its details on tap. */
export function Entry(props: {
  name: JSX.Element;
  brief?: JSX.Element;
  end?: JSX.Element;
  children: JSX.Element;
}) {
  const [open, setOpen] = createSignal(false);
  const detailsId = createUniqueId();
  return (
    <div class="catalogue-entry">
      <div class="catalogue-entry-line">
        <Toggle
          open={open()}
          controls={detailsId}
          onToggle={() => setOpen(!open())}
        >
          <span class="catalogue-toggle-text">
            <span class="catalogue-entry-name">{props.name}</span>
            <Show when={props.brief}>
              <span class="muted catalogue-summary">{props.brief}</span>
            </Show>
          </span>
        </Toggle>
        {props.end}
      </div>
      <div id={detailsId} class="catalogue-entry-details" hidden={!open()}>
        {props.children}
      </div>
    </div>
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

function stateText(facts: HomeFacts, program?: string): string {
  const state = facts.state;
  if (state.kind === "external") return text.homes.external;
  const projection = state.projection;
  switch (projection.state) {
    case "ok":
      return text.homes.ok;
    case "never":
      return text.homes.never;
    case "waiting":
      return text.homes.waiting(state.running, program);
    case "paused": {
      const path = projection.paths[0];
      return path ? text.homes.paused(path) : text.homes.pausedNoPath;
    }
    case "failed":
      return text.homes.failed;
  }
}

/** The tone of a home's state: waiting is a warning, paused and failed need him. */
export function chipTone(chip: HomeChip): "wait" | "alert" | undefined {
  if (chip === "paused" || chip === "failed") return "alert";
  return chip === "waiting" ? "wait" : undefined;
}

/** The homes group's summary: how many homes are in each state. */
export function HomeCounts(props: { counts: [HomeChip, number][] }) {
  return (
    <For each={props.counts}>
      {([chip, count], index) => (
        <>
          <Show when={index() > 0}> · </Show>
          <span data-tone={chipTone(chip)}>
            {text.homes.count(text.homes.counts[chip], count)}
          </span>
        </>
      )}
    </For>
  );
}

/**
 * One account folder: its name and state on one line; its revision, its
 * layer status and the full state open on tap.
 */
export function HomeRow(props: { state: CatalogueState; home: Home }) {
  const facts = () => homeFacts(props.state, props.home);
  const chip = () => homeChip(props.home);
  const programNames: Partial<Record<Home["client"], string>> =
    strings.accounts.clients;
  return (
    <div class="catalogue-home" data-home={props.home.id} data-state={chip()}>
      <Entry
        name={
          <span translate="no" class="catalogue-home-name">
            <ClientName client={props.home.client}>
              {props.home.name}
            </ClientName>
          </span>
        }
        end={
          <span class="catalogue-chip" data-tone={chipTone(chip())}>
            {text.homes.chips[chip()]}
          </span>
        }
      >
        <dl class="catalogue-home-facts">
          <div>
            <dt>{text.homes.revision}</dt>
            <dd translate="no">{revisionText(facts())}</dd>
          </div>
          <div>
            <dt>{text.homes.layer}</dt>
            <dd>{layerText(facts())}</dd>
          </div>
          <div data-tone={chipTone(chip())}>
            <dt>{text.homes.state}</dt>
            <dd>{stateText(facts(), programNames[props.home.client])}</dd>
          </div>
        </dl>
      </Entry>
    </div>
  );
}
