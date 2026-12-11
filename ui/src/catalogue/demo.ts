// The demo source of «Навыки и MCP» (S11-f): the state of the open demo
// dataset and the actions the screens call. Applying a choice reaches no core:
// the wire has no catalogue read or write yet, and a core source with the
// same actions takes this one's place once it does. The state lives for the
// page's lifetime.
import { createStore } from "solid-js";
import { readDataChoice } from "../data/source-choice";
import { demoCatalogueState } from "./demo-data";
import {
  addition,
  applyAddition,
  blankProject,
  nothing,
  type CatalogueState,
  type Choice,
  type ItemKind,
  type LayerMode,
  type MemoryMode,
  type Place,
  type ProjectChoices,
} from "./model";

export interface CatalogueActions {
  setItem(kind: ItemKind, name: string, on: boolean): void;
  setServer(name: string, on: boolean): void;
  setPlace(name: string, place: Place): void;
  setMemoryDefault(on: boolean): void;
  chooseLayer(mode: LayerMode): void;
  chooseMemory(mode: MemoryMode): void;
  /** «Добавить»: turns on what the picked answers add. */
  answer(question: string, picked: readonly string[]): void;
  /** «Пропустить»: records the question as seen and adds nothing. */
  skip(question: string): void;
  finishSetup(): void;
  /** The first setup once more, to add skills; earlier answers stay. */
  reopenSetup(): void;
  /** The layer dialog: ADE creates `rulesync.local.jsonc` (all conditions hold). */
  writeLayer(): void;
  /** The layer dialog: the owner adds the line himself. */
  showLayer(): void;
  /** «Отключить слой». */
  disableLayer(): void;
  setProjectMemory(key: string, choice: Choice): void;
  /** Option A: the owner consented to `project add` for this project (4.2). */
  registerMemory(key: string, name: string): void;
  setProjectScope(key: string, scope: ProjectChoices["scope"]): void;
  setProjectServer(key: string, name: string, choice: Choice): void;
}

export interface CatalogueSource {
  state: CatalogueState;
  actions: CatalogueActions;
}

/** A source over the given state; the tests and the page share it. */
export function createCatalogueSource(
  initial: CatalogueState,
): CatalogueSource {
  const [state, setState] = createStore<CatalogueState>(initial);
  const project = (key: string, edit: (choices: ProjectChoices) => void) =>
    setState((draft) => {
      const choices = (draft.projects[key] ??= blankProject());
      edit(choices);
    });
  const answered = (draft: CatalogueState, question: string) => {
    if (!draft.setup.answered.includes(question))
      draft.setup.answered.push(question);
  };
  const actions: CatalogueActions = {
    setItem: (kind, name, on) =>
      setState((draft) => {
        const found = draft.items.find(
          (item) => item.kind === kind && item.name === name,
        );
        if (found) found.on = on;
      }),
    setServer: (name, on) =>
      setState((draft) => {
        const server = draft.servers.find((item) => item.name === name);
        if (server) server.on = on;
      }),
    setPlace: (name, place) =>
      setState((draft) => {
        const server = draft.servers.find((item) => item.name === name);
        if (server) server.place = place;
      }),
    setMemoryDefault: (on) =>
      setState((draft) => {
        draft.memory = on;
      }),
    chooseLayer: (mode) =>
      setState((draft) => {
        draft.setup.layer = mode;
      }),
    chooseMemory: (mode) =>
      setState((draft) => {
        draft.setup.memory = mode;
      }),
    answer: (question, picked) =>
      setState((draft) => {
        const asked = draft.questions.find((item) => item.id === question);
        applyAddition(draft, asked ? addition(asked, picked) : nothing);
        answered(draft, question);
      }),
    skip: (question) =>
      setState((draft) => {
        answered(draft, question);
      }),
    finishSetup: () =>
      setState((draft) => {
        draft.setup.done = true;
      }),
    reopenSetup: () =>
      setState((draft) => {
        draft.setup.done = false;
      }),
    writeLayer: () =>
      setState((draft) => {
        if (!draft.layer || draft.layer.blockers.length > 0) return;
        draft.layer.state = "written";
        draft.setup.layer = "layer";
      }),
    showLayer: () =>
      setState((draft) => {
        if (!draft.layer) return;
        draft.layer.state = "shown";
        draft.setup.layer = "layer";
      }),
    disableLayer: () =>
      setState((draft) => {
        if (draft.layer) draft.layer.state = "off";
        if (draft.setup.layer === "layer") draft.setup.layer = "keep";
      }),
    setProjectMemory: (key, choice) =>
      project(key, (choices) => {
        choices.memory = choice;
      }),
    registerMemory: (key, name) =>
      project(key, (choices) => {
        choices.memory_project = name;
      }),
    setProjectScope: (key, scope) =>
      project(key, (choices) => {
        choices.scope = scope;
      }),
    setProjectServer: (key, name, choice) =>
      project(key, (choices) => {
        choices.servers[name] = choice;
      }),
  };
  return { state, actions };
}

let demo: CatalogueSource | undefined;

/** The open demo dataset's catalogue, made on first use. */
export function demoCatalogue(): CatalogueSource {
  if (!demo) {
    const choice = readDataChoice(location.search, false);
    demo = createCatalogueSource(
      demoCatalogueState(choice === "core" ? "demo" : choice),
    );
  }
  return demo;
}
