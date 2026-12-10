import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { strings } from "../strings";
import { agents } from "../terminal/agents";
import type { Command } from "./commands";

/** The client a command starts, whose mark goes before its title (ADE-23e). */
function commandClient(command: Command) {
  return Object.values(agents).find(
    (agent) => agent.command === command.title(),
  )?.client;
}

const text = strings.shell.palette;

export function CommandPalette(props: {
  id: string;
  open: boolean;
  commands: readonly Command[];
  onOpen: () => void;
  onClose: () => void;
}) {
  const labelId = createUniqueId();
  const resultsId = createUniqueId();
  const optionId = (index: number) => `${resultsId}-${index}`;
  const [query, setQuery] = createSignal("");
  const [index, setIndex] = createSignal(0);
  const results = createMemo(() => {
    const needle = query().trim().toLocaleLowerCase(strings.locale);
    return props.commands.filter(
      (command) =>
        command.available() &&
        command.title().toLocaleLowerCase(strings.locale).includes(needle),
    );
  });
  let dialog: HTMLDialogElement | undefined;
  let input: HTMLInputElement | undefined;

  createEffect(
    () => props.open,
    (open) => {
      if (open && dialog && !dialog.open) {
        setQuery("");
        setIndex(0);
        dialog.showModal();
        input?.focus();
      }
    },
  );

  onSettled(() => {
    const onKey = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.keyCode === 229 ||
        (!event.ctrlKey && !event.metaKey) ||
        event.altKey ||
        event.shiftKey ||
        (event.code !== "KeyK" && event.key.toLowerCase() !== "k")
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      if (!document.querySelector("dialog[open]")) props.onOpen();
    };
    // Reserve the shortcut before xterm handles it as the shell's Ctrl+K.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  const choose = (command: Command | undefined) => {
    if (!command) return;
    dialog?.close();
    props.onClose();
    command.run();
  };

  return (
    <dialog
      id={props.id}
      class="command-palette"
      aria-labelledby={labelId}
      ref={(element) => (dialog = element)}
      onClose={() => {
        if (!dialog?.open) props.onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) dialog?.close();
      }}
    >
      <div class="command-palette-body">
        <div class="command-palette-heading">
          <h2 id={labelId}>{text.title}</h2>
          <button
            type="button"
            class="ov-button quiet"
            onClick={() => dialog?.close()}
          >
            {text.close}
          </button>
        </div>
        <input
          ref={(element) => (input = element)}
          type="text"
          role="combobox"
          aria-label={text.search}
          aria-controls={resultsId}
          aria-expanded="true"
          aria-autocomplete="list"
          aria-activedescendant={
            results()[index()] ? optionId(index()) : undefined
          }
          placeholder={text.search}
          autocomplete="off"
          spellcheck={false}
          value={query()}
          onInput={(event) => {
            setQuery(event.currentTarget.value);
            setIndex(0);
          }}
          onKeyDown={(event) => {
            if (event.isComposing) return;
            const count = results().length;
            if (event.key === "Enter") {
              event.preventDefault();
              choose(results()[index()]);
            } else if (
              count &&
              (event.key === "ArrowDown" || event.key === "ArrowUp")
            ) {
              event.preventDefault();
              const next =
                (index() + (event.key === "ArrowDown" ? 1 : -1) + count) %
                count;
              setIndex(next);
              document
                .getElementById(optionId(next))
                ?.scrollIntoView({ block: "nearest" });
            }
          }}
        />
        <div
          class="command-palette-results"
          role="listbox"
          id={resultsId}
          aria-label={text.title}
        >
          <For each={results()}>
            {(command, position) => (
              <button
                type="button"
                class="command-option"
                role="option"
                id={optionId(position())}
                aria-selected={position() === index() ? "true" : "false"}
                tabindex="-1"
                onClick={() => choose(command)}
              >
                <Show when={commandClient(command)}>
                  {(client) => <ClientMark client={client()} />}
                </Show>
                {command.title()}
              </button>
            )}
          </For>
        </div>
        <Show when={results().length === 0}>
          <p class="muted" role="status">
            {text.empty}
          </p>
        </Show>
      </div>
    </dialog>
  );
}
