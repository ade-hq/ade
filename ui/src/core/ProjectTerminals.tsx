import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
} from "solid-js";
import type { CoreActions } from "../data/projects-source";
import { strings } from "../strings";
import { ErrorMessage, Progress, createAction } from "./parts";

const TerminalView = lazy(async () => ({
  default: (await import("../terminal/view")).TerminalView,
}));
const text = strings.terminal;

export function ProjectTerminals(props: {
  core: CoreActions;
  projectId: string;
}) {
  const heading = createUniqueId();
  const [chosen, setChosen] = createSignal<string>();
  const [activity, setActivity] = createSignal<string>(text.creating);
  const action = createAction(props.core);
  const client = () => props.core.terminalClient();
  const terminals = createMemo(() => props.core.terminals(props.projectId));
  const terminal = createMemo(() => {
    const list = terminals();
    return (
      list.find((item) => item.id === chosen()) ??
      list.find((item) => item.state === "running") ??
      list[0]
    );
  });
  const busy = () => !client() || action.running();

  function create() {
    setActivity(text.creating);
    void action.run(async (track) => {
      const created = await props.core.createTerminal(props.projectId, track);
      setChosen(created.id);
    });
  }

  function close() {
    const current = terminal();
    if (!current) return;
    setActivity(text.closing);
    void action.run((track) => props.core.closeTerminal(current, track));
  }

  return (
    <section class="project-terminals" aria-labelledby={heading}>
      <h4 id={heading}>{text.projectTitle}</h4>
      <div class="project-terminal-actions">
        <button
          type="button"
          class="primary"
          disabled={busy()}
          onClick={create}
        >
          {text.create}
        </button>
        <Show when={terminal()}>
          <select
            aria-label={text.select}
            onChange={(event) => setChosen(event.currentTarget.value)}
          >
            <For each={terminals()}>
              {(item) => (
                <option value={item.id} selected={item.id === terminal()?.id}>
                  {text.option(item.title, item.position)}
                </option>
              )}
            </For>
          </select>
          <button type="button" class="quiet" disabled={busy()} onClick={close}>
            {text.close}
          </button>
        </Show>
      </div>
      <Progress action={action} what={activity()} />
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
      <Show when={client()} keyed>
        {(connected) => (
          <Show when={terminal()?.id} keyed>
            {(id) => (
              <TerminalView
                client={connected}
                terminalId={id}
                label={text.screen}
              />
            )}
          </Show>
        )}
      </Show>
    </section>
  );
}
