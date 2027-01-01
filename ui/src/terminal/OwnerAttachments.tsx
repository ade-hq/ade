import {
  For,
  Show,
  createEffect,
  createOptimistic,
  createSignal,
  onCleanup,
} from "solid-js";
import { Portal } from "@solidjs/web";
import { CoreError, type CoreClient } from "../ipc/client";
import { base64, type Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { PaperclipIcon } from "../shell/icons";
import { strings } from "../strings";
import { runningAgent } from "./agents";
import { photoFile, preparePhoto } from "./attachment-photo";
import "./owner-attachments.css";

const MIB = 1024 * 1024;
const PHOTO_TYPES = "image/jpeg,image/png,.jpg,.jpeg,.png";
const text = () => strings.terminal.ownerAttachments;

export type AttachmentInsert = (
  upload: string,
  index: number,
  generation: number,
  pathOnly: boolean,
  automatic: boolean,
  current: () => boolean,
  writing: () => void,
) => Promise<boolean>;

type Receipt = Extract<Result<"attachment.put">, { file_id: string }>;
type Target = { project: string; terminal: string; generation: number };
type Published = {
  receipt: Receipt;
  client: CoreClient;
  upload: string;
  index: number;
};
type Notice = keyof ReturnType<typeof text>;

function attachmentState<T extends object>(initial: T) {
  let current = initial;
  const [committed, setCommitted] = createSignal({ state: initial });
  const [visible, setVisible] = createOptimistic<{ state: T }>();
  return {
    current: () => current,
    view: () => (visible() ?? committed()).state,
    update(changes: Partial<T>) {
      current = { ...current, ...changes };
      // A pending page read can hold the commit. Show the same snapshot meanwhile.
      const snapshot = { state: current };
      setCommitted(snapshot);
      setVisible(snapshot);
    },
  };
}

type RowState = {
  progress: number;
  notice?: Notice;
  preview?: string;
  published?: Published;
  writing: boolean;
  removed: boolean;
  file?: File;
};

function row(source: File) {
  return {
    source,
    ...attachmentState<RowState>({
      progress: 0,
      writing: false,
      removed: false,
    }),
  };
}

type Row = ReturnType<typeof row>;
type Upload = { client: CoreClient; id: string; rows: Row[] };
type Selection = {
  target: Target;
  instance: string;
  rows: Row[];
  phone: boolean;
  autoInsert: boolean;
  upload?: Upload;
};

function sameTarget(first: Target, second: Target | undefined): boolean {
  return (
    first.project === second?.project &&
    first.terminal === second.terminal &&
    first.generation === second.generation
  );
}

function wireName(name: string): string {
  // Keep the name shown in the preview. Send a single display name with no control bytes.
  const clean = name.replace(/[\p{Cc}\\/]/gu, "_");
  const encoded = new TextEncoder().encode(clean);
  return (
    new TextDecoder("utf-8", { fatal: false })
      .decode(encoded.subarray(0, 252))
      .replace(/\uFFFD$/u, "") || "file"
  );
}

function isReceipt(result: Result<"attachment.put">): result is Receipt {
  return (
    "file_id" in result &&
    typeof result.file_id === "string" &&
    "path" in result &&
    typeof result.path === "string"
  );
}

function reason(error: CoreError): Notice {
  if (
    error.code === "generation_mismatch" ||
    error.code === "terminal_not_running"
  )
    return "restarted";
  switch (error.payload.details.reason) {
    case "attachment_photo_size":
      return "photoLarge";
    case "attachment_file_size":
      return "fileLarge";
    case "attachment_photo_format":
      return "photoFormat";
    case "attachment_total_size":
      return "totalLarge";
    case "attachment_count":
      return "tooMany";
    case "attachment_image_unsupported":
      return "imageUnsupported";
    case "attachment_image_format":
      return "imageFormat";
    case "attachment_storage":
    case "attachment_checkout":
      return "storage";
    case "attachment_in_progress":
      return "inProgress";
    case "attachment_uncertain":
      return "uncertain";
    case "attachment_connection":
      return "connectionLost";
    default:
      return "refused";
  }
}

export function OwnerAttachments(props: {
  project: string;
  terminal?: Common_Terminal;
  client?: CoreClient;
  active: boolean;
  insert?: AttachmentInsert;
  /** The window's header row takes the button; a phone keeps it in the strip. */
  buttonHost?: HTMLElement;
}) {
  const panel = attachmentState<{
    selection?: Selection;
    transferring: boolean;
    inserting: boolean;
    feedback?: { target: Target; notice: Notice };
  }>({ transferring: false, inserting: false });
  const [menu, setMenu] = createSignal(false);
  let files!: HTMLInputElement;
  let photos!: HTMLInputElement;
  let camera!: HTMLInputElement;
  let choosing:
    | { target: Target; client: CoreClient; phone: boolean; stayed: boolean }
    | undefined;

  const target = (): Target | undefined => {
    const tab = props.terminal;
    if (!props.active || tab?.state !== "running") return;
    const client = runningAgent(tab);
    if (client !== "codex" && client !== "claude_code") return;
    return {
      project: props.project,
      terminal: tab.id,
      generation: tab.generation,
    };
  };

  const notice = () => {
    const message = panel.view().feedback;
    return message && sameTarget(message.target, target())
      ? message.notice
      : undefined;
  };

  const permitted = () => {
    const core = props.client;
    return core?.welcome.features.includes("attachments") &&
      core.welcome.grants.some(
        ({ ops, scope }) =>
          (ops.includes("*") || ops.includes("attachment.put")) &&
          (scope.kind === "all" ||
            (scope.kind === "project" && scope.project_id === props.project)),
      )
      ? core
      : undefined;
  };

  const shownSelection = () => {
    const current = panel.view().selection;
    return current?.target.project === props.project &&
      current.target.terminal === props.terminal?.id
      ? current
      : undefined;
  };
  const rows = () =>
    shownSelection()?.rows.filter((item) => !item.view().removed) ?? [];
  const busy = (state: ReturnType<typeof panel.current>) =>
    state.transferring || state.inserting;
  const phone = () => permitted()?.welcome.principal.kind === "phone";
  const offered = () => Boolean(target() && permitted());
  const canChoose = (
    state: ReturnType<typeof panel.current>,
    readRow: (item: Row) => RowState,
  ) =>
    Boolean(
      permitted() &&
      props.insert &&
      target() &&
      !busy(state) &&
      !state.selection?.rows.some((item) => !readRow(item).removed),
    );

  const cancel = (upload: Upload, index?: number) =>
    upload.client
      .request("attachment.put", {
        action: "cancel",
        upload_id: upload.id,
        ...(index === undefined ? {} : { index }),
      })
      .catch(() => undefined);

  function dismiss(item: Row) {
    const { preview } = item.current();
    item.update({ removed: true, preview: undefined });
    if (preview) URL.revokeObjectURL(preview);
  }

  function remove(item: Row) {
    const { removed, writing } = item.current();
    if (removed || writing) return;
    dismiss(item);
    const upload = panel.current().selection?.upload;
    const index = upload?.rows.indexOf(item);
    if (upload && index !== undefined && index >= 0) void cancel(upload, index);
  }

  function checkBinding(
    current: Selection,
    shown: Target | undefined,
    tab: Common_Terminal | undefined,
    client: CoreClient | undefined,
    allowed: CoreClient | undefined,
  ) {
    if (
      !sameTarget(current.target, shown) ||
      allowed?.welcome.core.instance_id !== current.instance ||
      (current.upload && current.upload.client !== client)
    ) {
      current.autoInsert = false;
    }
    if (
      tab?.id === current.target.terminal &&
      (tab.generation !== current.target.generation ||
        (client && client.welcome.core.instance_id !== current.instance))
    ) {
      for (const item of current.rows) {
        const { removed, writing } = item.current();
        if (!removed && !writing) item.update({ notice: "restarted" });
      }
      if (current.upload) void cancel(current.upload);
    }
  }

  createEffect(
    () => ({
      shown: target(),
      tab: props.terminal,
      client: props.client,
      allowed: permitted(),
    }),
    ({ shown, tab, client, allowed }, previous) => {
      // The agent took its next turn: the draft the line spoke of has gone.
      const told = panel.current().feedback;
      if (
        told?.notice === "inserted" &&
        tab?.id === told.target.terminal &&
        previous?.tab?.id === tab.id &&
        previous.tab.agent?.state !== "running" &&
        tab.agent?.state === "running"
      )
        panel.update({ feedback: undefined });
      if (!shown) setMenu(false);
      if (
        choosing &&
        (!sameTarget(choosing.target, shown) || choosing.client !== allowed)
      )
        choosing.stayed = false;
      const current = panel.current().selection;
      if (current) checkBinding(current, shown, tab, client, allowed);
    },
  );

  onCleanup(() => {
    const current = panel.current().selection;
    if (!current) return;
    current.autoInsert = false;
    for (const item of current.rows) dismiss(item);
    if (current.upload) void cancel(current.upload);
  });

  function choose(input: HTMLInputElement) {
    const current = target();
    const client = permitted();
    if (
      !current ||
      !client ||
      !canChoose(panel.current(), (item) => item.current())
    )
      return;
    choosing = {
      target: current,
      client,
      phone: client.welcome.principal.kind === "phone",
      stayed: true,
    };
    setMenu(false);
    panel.update({ feedback: undefined });
    input.value = "";
    input.click();
  }

  async function selected(input: HTMLInputElement) {
    const chosen = choosing;
    choosing = undefined;
    const selectedFiles = Array.from(input.files ?? []);
    input.value = "";
    if (!chosen || selectedFiles.length === 0) return;
    if (selectedFiles.length > 8) {
      panel.update({ feedback: { target: chosen.target, notice: "tooMany" } });
      return;
    }
    const current: Selection = {
      target: chosen.target,
      instance: chosen.client.welcome.core.instance_id,
      rows: selectedFiles.map(row),
      phone: chosen.phone,
      autoInsert: chosen.stayed && chosen.client === props.client,
    };
    checkBinding(current, target(), props.terminal, props.client, permitted());
    panel.update({ selection: current, transferring: true });
    try {
      for (const item of current.rows) {
        if (item.current().removed) continue;
        try {
          const file = await preparePhoto(item.source, current.phone);
          if (item.current().removed) continue;
          const photo = photoFile(file);
          let notice: Notice | undefined;
          if (photo && file.size > 10 * MIB) notice = "photoLarge";
          else if (file.size > 32 * MIB) notice = "fileLarge";
          item.update({
            file,
            preview: photo ? URL.createObjectURL(file) : undefined,
            ...(notice === undefined ? {} : { notice }),
          });
        } catch {
          if (!item.current().removed) item.update({ notice: "photoFormat" });
        }
      }
      await transfer(current, chosen.client);
    } finally {
      panel.update({ transferring: false });
    }
  }

  function canRetry(
    current: Selection,
    state: ReturnType<typeof panel.current>,
    readRow: (item: Row) => RowState,
    client = permitted(),
  ) {
    return (
      !busy(state) &&
      sameTarget(current.target, target()) &&
      client?.welcome.core.instance_id === current.instance &&
      current.rows.some((item) => {
        const { removed, published, notice } = readRow(item);
        return (
          !removed &&
          !published &&
          (notice === "connectionLost" || notice === "totalLarge")
        );
      })
    );
  }

  async function retry() {
    const client = permitted();
    const state = panel.current();
    const current = state.selection;
    if (
      !client ||
      !current ||
      !canRetry(current, state, (item) => item.current(), client)
    )
      return;
    current.autoInsert = true;
    panel.update({ transferring: true });
    try {
      await transfer(current, client);
    } finally {
      panel.update({ transferring: false });
    }
  }

  async function transfer(current: Selection, client: CoreClient) {
    const pending: { item: Row; file: File }[] = [];
    for (const item of current.rows) {
      const { file, removed, published, notice } = item.current();
      if (
        file &&
        !removed &&
        !published &&
        (notice === undefined ||
          notice === "connectionLost" ||
          notice === "totalLarge")
      )
        pending.push({ item, file });
    }
    if (!pending.length) return;
    if (pending.reduce((total, { file }) => total + file.size, 0) > 64 * MIB) {
      for (const { item } of pending) item.update({ notice: "totalLarge" });
      return;
    }
    if (client !== props.client) {
      for (const { item } of pending) item.update({ notice: "connectionLost" });
      return;
    }
    for (const { item } of pending)
      item.update({ notice: undefined, progress: 0 });
    let upload: Upload | undefined;
    try {
      const begin = await client.request("attachment.put", {
        action: "begin",
        project_id: current.target.project,
        terminal_id: current.target.terminal,
        expect_generation: current.target.generation,
        surface: "terminal",
        files: pending.map(({ file }) => ({
          name: wireName(file.name),
          size: file.size,
        })),
      });
      if (!("upload_id" in begin) || typeof begin.upload_id !== "string")
        throw new Error("Invalid attachment upload response");
      upload = {
        client,
        id: begin.upload_id,
        rows: pending.map(({ item }) => item),
      };
      current.upload = upload;
      for (const [index, { item, file }] of pending.entries()) {
        if (item.current().removed) {
          await cancel(upload, index);
          continue;
        }
        try {
          const published = await sendFile(upload, item, index, file);
          if (!published) continue;
          if (current.autoInsert) await insert(item, true);
        } catch (error) {
          if (
            !(error instanceof CoreError) ||
            reason(error) === "connectionLost" ||
            reason(error) === "restarted" ||
            client !== props.client
          )
            throw error;
          if (!item.current().removed) item.update({ notice: reason(error) });
          await cancel(upload, index);
        }
      }
    } catch (error) {
      const status =
        client !== props.client || !(error instanceof CoreError)
          ? "connectionLost"
          : reason(error);
      current.autoInsert = false;
      for (const { item } of pending) {
        const { removed, published, notice } = item.current();
        if (!removed && !published && notice === undefined)
          item.update({ notice: status });
      }
      if (upload) await cancel(upload);
    }
  }

  async function sendFile(
    upload: Upload,
    item: Row,
    index: number,
    file: File,
  ) {
    const chunk = Math.min(
      MIB,
      Math.floor((upload.client.welcome.limits.max_frame_bytes - 512) / 4) * 3,
    );
    if (chunk < 1) throw new Error("The attachment frame is too small");
    for (let offset = 0; offset < file.size;) {
      const expected = Math.min(offset + chunk, file.size);
      const bytes = await file.slice(offset, expected).arrayBuffer();
      if (item.current().removed) return false;
      const part = await upload.client.request("attachment.put", {
        action: "part",
        upload_id: upload.id,
        index,
        offset,
        data: base64(new Uint8Array(bytes)),
      });
      if (!("next_offset" in part) || part.next_offset !== expected)
        throw new Error("Invalid attachment offset");
      offset = expected;
      item.update({ progress: offset });
    }
    if (item.current().removed) return false;
    const receipt = await upload.client.request("attachment.put", {
      action: "finish",
      upload_id: upload.id,
      index,
    });
    if (!isReceipt(receipt)) throw new Error("Invalid attachment receipt");
    if (item.current().removed) return false;
    item.update({
      published: { receipt, client: upload.client, upload: upload.id, index },
    });
    return true;
  }

  function canInsert(current: Selection, state: RowState) {
    return (
      !state.removed &&
      state.published &&
      props.insert &&
      sameTarget(current.target, target()) &&
      permitted() === state.published.client
    );
  }

  const pathOnly = (notice: Notice | undefined) =>
    notice === "imageUnsupported" || notice === "imageFormat";

  async function insert(item: Row, automatic: boolean) {
    const send = props.insert;
    const state = item.current();
    const { published } = state;
    const { selection: current, inserting, transferring } = panel.current();
    if (
      !send ||
      !published ||
      !current?.rows.includes(item) ||
      inserting ||
      (!automatic && transferring) ||
      !canInsert(current, state)
    )
      return;
    panel.update({ inserting: true });
    try {
      const inserted = await send(
        published.upload,
        published.index,
        current.target.generation,
        !automatic && pathOnly(state.notice),
        automatic,
        () =>
          Boolean(
            canInsert(current, item.current()) &&
            (!automatic || current.autoInsert),
          ),
        () => item.update({ writing: true }),
      );
      if (inserted) {
        dismiss(item);
        panel.update({
          feedback: { target: current.target, notice: "inserted" },
        });
      }
    } catch (error) {
      const detail = error instanceof CoreError ? reason(error) : "uncertain";
      const partial =
        error instanceof CoreError &&
        (error.code === "pty_io" ||
          error.code === "internal" ||
          (error.code === "timeout" &&
            error.payload.details.what === "input") ||
          (typeof error.payload.details.written === "number" &&
            error.payload.details.written > 0));
      if (
        detail === "uncertain" ||
        partial ||
        (item.current().writing && props.client !== published.client)
      ) {
        dismiss(item);
        panel.update({
          feedback: { target: current.target, notice: "uncertain" },
        });
      } else if (!item.current().removed) {
        item.update({ notice: detail });
      }
    } finally {
      item.update({ writing: false });
      panel.update({ inserting: false });
    }
  }

  async function copyPath(item: Row) {
    const { removed, published } = item.current();
    const path = published?.receipt.path;
    if (removed || !path) return;
    try {
      await navigator.clipboard.writeText(path);
      item.update({ notice: "copied" });
    } catch {
      item.update({ notice: "copyFailed" });
    }
  }

  return (
    <>
      <input
        hidden
        type="file"
        multiple
        ref={(element) => (files = element)}
        onChange={(event) => void selected(event.currentTarget)}
      />
      <input
        hidden
        type="file"
        multiple
        accept={PHOTO_TYPES}
        ref={(element) => (photos = element)}
        onChange={(event) => void selected(event.currentTarget)}
      />
      <input
        hidden
        type="file"
        accept={PHOTO_TYPES}
        capture="environment"
        ref={(element) => (camera = element)}
        onChange={(event) => void selected(event.currentTarget)}
      />
      <Show when={offered() && !phone() ? props.buttonHost : undefined} keyed>
        {(mount) => (
          <Portal mount={mount}>
            <button
              type="button"
              class="quiet icon-button terminal-attach-file"
              disabled={!canChoose(panel.view(), (item) => item.view())}
              aria-label={text().attachFile}
              title={text().attachFile}
              onClick={() => choose(files)}
            >
              <PaperclipIcon />
            </button>
          </Portal>
        )}
      </Show>
      {/* In the window the strip stands only while it has something to show. */}
      <Show when={(offered() && (phone() || notice())) || rows().length > 0}>
        <div class="owner-attachments">
          <Show when={offered() && phone()}>
            <div class="owner-attachment-actions">
              <button
                type="button"
                class="quiet"
                disabled={!canChoose(panel.view(), (item) => item.view())}
                aria-expanded={menu() ? "true" : "false"}
                onClick={() => setMenu((open) => !open)}
              >
                {text().attach}
              </button>
              <Show when={menu()}>
                <button
                  type="button"
                  class="quiet"
                  onClick={() => choose(photos)}
                >
                  {text().photos}
                </button>
                <button
                  type="button"
                  class="quiet"
                  onClick={() => choose(camera)}
                >
                  {text().camera}
                </button>
                <button
                  type="button"
                  class="quiet"
                  onClick={() => choose(files)}
                >
                  {text().files}
                </button>
              </Show>
            </div>
          </Show>
          <Show when={notice()}>
            {(message) => (
              <Show
                when={!phone()}
                fallback={<p role="status">{text()[message()]}</p>}
              >
                <div class="owner-attachment-notice">
                  <p role="status">{text()[message()]}</p>
                  <button
                    class="quiet icon-button"
                    type="button"
                    aria-label={strings.terminal.output.close}
                    title={strings.terminal.output.close}
                    onClick={() => panel.update({ feedback: undefined })}
                  >
                    ×
                  </button>
                </div>
              </Show>
            )}
          </Show>
          <Show when={shownSelection()}>
            {(current) => (
              <>
                <For each={rows()}>
                  {(item) => {
                    const rowView = item.view;
                    return (
                      <div class="owner-attachment-row">
                        <Show when={rowView().preview}>
                          {(src) => <img src={src()} alt="" />}
                        </Show>
                        <div class="owner-attachment-file">
                          <span dir="auto" title={item.source.name}>
                            {item.source.name}
                          </span>
                          <Show when={rowView().notice}>
                            {(message) => (
                              <p role="status">{text()[message()]}</p>
                            )}
                          </Show>
                          <Show
                            when={!rowView().published && !rowView().notice}
                          >
                            <progress
                              aria-label={text().progress}
                              max={Math.max(1, rowView().file?.size ?? 1)}
                              value={rowView().progress}
                            />
                          </Show>
                          <Show
                            when={
                              rowView().published &&
                              !rowView().writing &&
                              rowView().notice !== "restarted"
                            }
                          >
                            <div class="owner-attachment-actions">
                              <Show
                                when={canInsert(current(), rowView())}
                                fallback={
                                  <button
                                    type="button"
                                    class="quiet"
                                    onClick={() => void copyPath(item)}
                                  >
                                    {text().copyPath}
                                  </button>
                                }
                              >
                                <button
                                  type="button"
                                  class="quiet"
                                  disabled={busy(panel.view())}
                                  onClick={() => void insert(item, false)}
                                >
                                  {pathOnly(rowView().notice)
                                    ? text().insertPath
                                    : text().insert}
                                </button>
                                <Show when={rowView().notice === "refused"}>
                                  <button
                                    type="button"
                                    class="quiet"
                                    onClick={() => void copyPath(item)}
                                  >
                                    {text().copyPath}
                                  </button>
                                </Show>
                              </Show>
                              <Show when={rowView().notice === "copyFailed"}>
                                <input
                                  type="text"
                                  readonly
                                  value={rowView().published?.receipt.path}
                                  aria-label={text().copyPath}
                                  onFocus={(event) =>
                                    event.currentTarget.select()
                                  }
                                />
                              </Show>
                            </div>
                          </Show>
                          <Show when={rowView().writing}>
                            <p role="status">{text().writing}</p>
                          </Show>
                        </div>
                        <Show when={!rowView().writing}>
                          <button
                            class="quiet icon-button"
                            type="button"
                            aria-label={text().cancel}
                            onClick={() => remove(item)}
                          >
                            ×
                          </button>
                        </Show>
                      </div>
                    );
                  }}
                </For>
                <Show
                  when={canRetry(current(), panel.view(), (item) =>
                    item.view(),
                  )}
                >
                  <button
                    type="button"
                    class="quiet"
                    onClick={() => void retry()}
                  >
                    {text().retry}
                  </button>
                </Show>
              </>
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}
