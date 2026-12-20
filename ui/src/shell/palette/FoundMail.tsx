// A message outside a task, opened from the palette (ADE-281, review B6):
// such a message has no thread to open, so it shows here on its own, read
// whole from the core, with a way on to its agent or project.
import { Show, createEffect, createSignal, createUniqueId } from "solid-js";
import { beginArrival } from "../../actions/arrival";
import type { FoundItem } from "../../actions/context";
import type { Common_TaskMail } from "../../ipc/wire.generated";
import { strings } from "../../strings";
import { RichText } from "../../team/parts";

const text = strings.actions.mailView;

type Read =
  | { state: "reading" }
  | { state: "read"; mail: Common_TaskMail }
  | { state: "partial" };

export function FoundMail(props: {
  item: FoundItem | null;
  read: (projectId: string, id: string) => Promise<Common_TaskMail | null>;
  onClose: () => void;
  onOpenAgent: (projectId: string, roleId: string) => void;
  onOpenProject: (projectId: string) => void;
}) {
  const heading = createUniqueId();
  const [read, setRead] = createSignal<Read>({ state: "reading" });
  let dialog: HTMLDialogElement | undefined;
  let asked = 0;

  createEffect(
    () => props.item,
    (item) => {
      if (!item) {
        if (dialog?.open) dialog.close();
        return;
      }
      const turn = ++asked;
      setRead({ state: "reading" });
      if (dialog && !dialog.open) dialog.showModal();
      props.read(item.projectId, item.id).then(
        (mail) => {
          if (turn !== asked) return;
          setRead(mail ? { state: "read", mail } : { state: "partial" });
        },
        () => {
          if (turn === asked) setRead({ state: "partial" });
        },
      );
    },
  );

  const kind = (item: FoundItem) => {
    const kinds: Partial<Record<string, string>> = strings.actions.mailKinds;
    return kinds[item.state ?? ""] ?? kinds.note ?? "";
  };
  // The palette's own way on, as its rows are: another tab it opens ends
  // with the focus there and the page where it was (arrival.ts). The dialog
  // closes first, so the focus it gives back comes before the move.
  const go = (then: () => void) => {
    dialog?.close();
    props.onClose();
    beginArrival().act(then);
  };

  return (
    <dialog
      ref={(element) => (dialog = element)}
      class="core-dialog found-mail"
      aria-labelledby={heading}
      onClose={() => props.onClose()}
    >
      <Show when={props.item} keyed>
        {(item) => (
          <div class="core-form">
            <h2 id={heading} tabindex="-1" autofocus>
              {kind(item)}
            </h2>
            <p class="muted found-mail-meta">
              <Show when={item.detail}>
                {(sender) => <span>{text.from(sender())}</span>}
              </Show>
              <Show
                when={(() => {
                  const now = read();
                  return now.state === "read" ? now.mail.sent_at : null;
                })()}
              >
                {(at) => <time>{strings.team.at(at())}</time>}
              </Show>
            </p>
            {(() => {
              const now = read();
              if (now.state === "read")
                return (
                  <p class="found-mail-text">
                    <RichText text={now.mail.text} />
                  </p>
                );
              return (
                <>
                  <p class="found-mail-text">{item.title}</p>
                  <p class="muted" role="status">
                    {now.state === "reading" ? text.reading : text.partial}
                  </p>
                </>
              );
            })()}
            <div class="core-form-actions">
              <Show
                when={item.roleId}
                fallback={
                  <button
                    type="button"
                    class="primary"
                    onClick={() =>
                      go(() => props.onOpenProject(item.projectId))
                    }
                  >
                    {text.openProject}
                  </button>
                }
              >
                {(roleId) => (
                  <button
                    type="button"
                    class="primary"
                    onClick={() =>
                      go(() => props.onOpenAgent(item.projectId, roleId()))
                    }
                  >
                    {text.openAgent}
                  </button>
                )}
              </Show>
              <button type="button" onClick={() => dialog?.close()}>
                {text.close}
              </button>
            </div>
          </div>
        )}
      </Show>
    </dialog>
  );
}
