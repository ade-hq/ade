import { For, Show, createEffect, createSignal, onCleanup } from "solid-js";
import { CoreError, type CoreClient } from "../ipc/client";
import { base64, type Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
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

function row(source: File) {
  const [progress, setProgress] = createSignal(0);
  const [notice, setNotice] = createSignal<Notice>();
  const [preview, setPreview] = createSignal<string>();
  const [published, setPublished] = createSignal<Published>();
  const [writing, setWriting] = createSignal(false);
  const [removed, setRemoved] = createSignal(false);
  const [file, setFile] = createSignal<File>();
  return {
    source,
    progress,
    setProgress,
    notice,
    setNotice,
    preview,
    setPreview,
    published,
    setPublished,
    writing,
    setWriting,
    removed,
    setRemoved,
    file,
    setFile,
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
    case "attachment_image_unknown":
      return "imageUnknown";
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
}) {
  const [selection, setSelection] = createSignal<Selection>();
  const [transferring, setTransferring] = createSignal(false);
  const [inserting, setInserting] = createSignal(false);
  const [menu, setMenu] = createSignal(false);
  const [feedback, setFeedback] = createSignal<{
    target: Target;
    notice: Notice;
  }>();
  let files!: HTMLInputElement;
  let photos!: HTMLInputElement;
  let camera!: HTMLInputElement;
  let choosing:
    | { target: Target; client: CoreClient; phone: boolean; stayed: boolean }
    | undefined;

  const target = (): Target | undefined => {
    const tab = props.terminal;
    return props.active &&
      tab?.state === "running" &&
      runningAgent(tab) === "codex"
      ? { project: props.project, terminal: tab.id, generation: tab.generation }
      : undefined;
  };

  const notice = () => {
    const message = feedback();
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
    const current = selection();
    return current?.target.project === props.project &&
      current.target.terminal === props.terminal?.id
      ? current
      : undefined;
  };
  const rows = () =>
    shownSelection()?.rows.filter((item) => !item.removed()) ?? [];
  const busy = () => transferring() || inserting();
  const phone = () => permitted()?.welcome.principal.kind === "phone";
  const canChoose = () =>
    Boolean(
      permitted() &&
      props.insert &&
      target() &&
      !busy() &&
      !selection()?.rows.some((item) => !item.removed()),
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
    item.setRemoved(true);
    const preview = item.preview();
    if (preview) URL.revokeObjectURL(preview);
    item.setPreview(undefined);
  }

  function remove(item: Row) {
    if (item.writing()) return;
    dismiss(item);
    const upload = selection()?.upload;
    const index = upload?.rows.indexOf(item);
    if (upload && index !== undefined && index >= 0) void cancel(upload, index);
  }

  createEffect(
    () => ({
      current: selection(),
      shown: target(),
      tab: props.terminal,
      client: props.client,
      allowed: permitted(),
    }),
    ({ current, shown, tab, client, allowed }) => {
      if (!shown) setMenu(false);
      if (
        choosing &&
        (!sameTarget(choosing.target, shown) || choosing.client !== allowed)
      )
        choosing.stayed = false;
      if (!current) return;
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
        for (const item of current.rows)
          if (!item.removed() && !item.writing()) item.setNotice("restarted");
        if (current.upload) void cancel(current.upload);
      }
    },
  );

  onCleanup(() => {
    const current = selection();
    if (!current) return;
    current.autoInsert = false;
    for (const item of current.rows) dismiss(item);
    if (current.upload) void cancel(current.upload);
  });

  function choose(input: HTMLInputElement) {
    const current = target();
    const client = permitted();
    if (!current || !client || !canChoose()) return;
    choosing = { target: current, client, phone: phone(), stayed: true };
    setMenu(false);
    setFeedback(undefined);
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
      setFeedback({ target: chosen.target, notice: "tooMany" });
      return;
    }
    const current: Selection = {
      target: chosen.target,
      instance: chosen.client.welcome.core.instance_id,
      rows: selectedFiles.map(row),
      phone: chosen.phone,
      autoInsert:
        chosen.stayed &&
        sameTarget(chosen.target, target()) &&
        chosen.client === props.client,
    };
    setSelection(current);
    setTransferring(true);
    try {
      for (const item of current.rows) {
        if (item.removed()) continue;
        try {
          const file = await preparePhoto(item.source, current.phone);
          if (item.removed()) continue;
          item.setFile(file);
          if (photoFile(file)) item.setPreview(URL.createObjectURL(file));
          if (photoFile(file) && file.size > 10 * MIB)
            item.setNotice("photoLarge");
          else if (file.size > 32 * MIB) item.setNotice("fileLarge");
        } catch {
          if (!item.removed()) item.setNotice("photoFormat");
        }
      }
      await transfer(current, chosen.client);
    } finally {
      setTransferring(false);
    }
  }

  function canRetry(current: Selection) {
    return (
      !busy() &&
      sameTarget(current.target, target()) &&
      permitted()?.welcome.core.instance_id === current.instance &&
      current.rows.some(
        (item) =>
          !item.removed() &&
          !item.published() &&
          (item.notice() === "connectionLost" ||
            item.notice() === "totalLarge"),
      )
    );
  }

  async function retry(current: Selection) {
    const client = permitted();
    if (!client || !canRetry(current)) return;
    current.autoInsert = true;
    setTransferring(true);
    try {
      await transfer(current, client);
    } finally {
      setTransferring(false);
    }
  }

  async function transfer(current: Selection, client: CoreClient) {
    const pending = current.rows.filter((item) => {
      const status = item.notice();
      return (
        !item.removed() &&
        !item.published() &&
        item.file() &&
        (status === undefined ||
          status === "connectionLost" ||
          status === "totalLarge")
      );
    });
    console.log(
      "ADE-1206 transfer",
      JSON.stringify({
        pending: pending.length,
        rows: current.rows.map((item) => ({
          file: Boolean(item.file()),
          removed: item.removed(),
          published: Boolean(item.published()),
          notice: item.notice() ?? null,
        })),
        sameClient: client === props.client,
      }),
    );
    if (!pending.length) return;
    if (
      pending.reduce((total, item) => total + (item.file()?.size ?? 0), 0) >
      64 * MIB
    ) {
      for (const item of pending) item.setNotice("totalLarge");
      return;
    }
    if (client !== props.client) {
      for (const item of pending) item.setNotice("connectionLost");
      return;
    }
    for (const item of pending) {
      item.setNotice(undefined);
      item.setProgress(0);
    }
    let upload: Upload | undefined;
    try {
      const begin = await client.request("attachment.put", {
        action: "begin",
        project_id: current.target.project,
        terminal_id: current.target.terminal,
        expect_generation: current.target.generation,
        surface: "terminal",
        files: pending.map(({ file, source }) => ({
          name: wireName(file()?.name ?? source.name),
          size: file()?.size ?? 0,
        })),
      });
      if (!("upload_id" in begin) || typeof begin.upload_id !== "string")
        throw new Error("Invalid attachment upload response");
      upload = { client, id: begin.upload_id, rows: pending };
      current.upload = upload;
      for (const [index, item] of pending.entries()) {
        if (item.removed()) {
          await cancel(upload, index);
          continue;
        }
        try {
          const published = await sendFile(upload, item, index);
          if (!published) continue;
          if (current.autoInsert && props.insert)
            await insert(current, item, false, true);
        } catch (error) {
          if (
            !(error instanceof CoreError) ||
            reason(error) === "connectionLost" ||
            reason(error) === "restarted" ||
            client !== props.client
          )
            throw error;
          if (!item.removed()) item.setNotice(reason(error));
          await cancel(upload, index);
        }
      }
    } catch (error) {
      const status =
        client !== props.client || !(error instanceof CoreError)
          ? "connectionLost"
          : reason(error);
      current.autoInsert = false;
      for (const item of pending) {
        if (!item.removed() && !item.published() && item.notice() === undefined)
          item.setNotice(status);
      }
      if (upload) await cancel(upload);
    }
  }

  async function sendFile(upload: Upload, item: Row, index: number) {
    const file = item.file();
    if (!file) return false;
    const chunk = Math.min(
      MIB,
      Math.floor((upload.client.welcome.limits.max_frame_bytes - 512) / 4) * 3,
    );
    if (chunk < 1) throw new Error("The attachment frame is too small");
    for (let offset = 0; offset < file.size;) {
      const expected = Math.min(offset + chunk, file.size);
      const bytes = await file.slice(offset, expected).arrayBuffer();
      if (item.removed()) return false;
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
      item.setProgress(offset);
    }
    if (item.removed()) return false;
    const receipt = await upload.client.request("attachment.put", {
      action: "finish",
      upload_id: upload.id,
      index,
    });
    if (!isReceipt(receipt)) throw new Error("Invalid attachment receipt");
    if (item.removed()) return false;
    item.setPublished({
      receipt,
      client: upload.client,
      upload: upload.id,
      index,
    });
    return true;
  }

  function canInsert(current: Selection, item: Row) {
    return (
      !item.removed() &&
      props.insert &&
      sameTarget(current.target, target()) &&
      permitted() === item.published()?.client
    );
  }

  async function insert(
    current: Selection,
    item: Row,
    pathOnly: boolean,
    automatic: boolean,
  ) {
    const send = props.insert;
    const published = item.published();
    if (!send || !published || !canInsert(current, item) || inserting()) return;
    setInserting(true);
    try {
      const inserted = await send(
        published.upload,
        published.index,
        current.target.generation,
        pathOnly,
        automatic,
        () =>
          Boolean(
            canInsert(current, item) && (!automatic || current.autoInsert),
          ),
        () => item.setWriting(true),
      );
      if (inserted) {
        dismiss(item);
        setFeedback({ target: current.target, notice: "inserted" });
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
        (item.writing() && props.client !== published.client)
      ) {
        dismiss(item);
        setFeedback({ target: current.target, notice: "uncertain" });
      } else if (!item.removed()) {
        item.setNotice(detail);
      }
    } finally {
      item.setWriting(false);
      setInserting(false);
    }
  }

  async function copyPath(item: Row) {
    const path = item.published()?.receipt.path;
    if (!path) return;
    try {
      await navigator.clipboard.writeText(path);
      item.setNotice("copied");
    } catch {
      item.setNotice("copyFailed");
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
      <Show when={(target() && permitted()) || rows().length > 0}>
        <div class="owner-attachments">
          <Show when={target() && permitted()}>
            <div class="owner-attachment-actions">
              <button
                type="button"
                class="quiet"
                disabled={!canChoose()}
                aria-expanded={
                  phone() ? (menu() ? "true" : "false") : undefined
                }
                onClick={() => (phone() ? setMenu(!menu()) : choose(files))}
              >
                {text().attach}
              </button>
              <Show when={menu() && phone()}>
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
            {(message) => <p role="status">{text()[message()]}</p>}
          </Show>
          <Show when={shownSelection()}>
            {(current) => (
              <>
                <For each={rows()}>
                  {(item) => {
                    const pathOnly = () =>
                      item.notice() === "imageUnknown" ||
                      item.notice() === "imageUnsupported" ||
                      item.notice() === "imageFormat";
                    return (
                      <div class="owner-attachment-row">
                        <Show when={item.preview()}>
                          {(src) => <img src={src()} alt="" />}
                        </Show>
                        <div class="owner-attachment-file">
                          <span dir="auto" title={item.source.name}>
                            {item.source.name}
                          </span>
                          <Show when={item.notice()}>
                            {(message) => (
                              <p role="status">{text()[message()]}</p>
                            )}
                          </Show>
                          <Show when={!item.published() && !item.notice()}>
                            <progress
                              aria-label={text().progress}
                              max={Math.max(1, item.file()?.size ?? 1)}
                              value={item.progress()}
                            />
                          </Show>
                          <Show
                            when={
                              item.published() &&
                              !item.writing() &&
                              item.notice() !== "restarted"
                            }
                          >
                            <div class="owner-attachment-actions">
                              <Show
                                when={canInsert(current(), item)}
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
                                  disabled={busy()}
                                  onClick={() =>
                                    void insert(
                                      current(),
                                      item,
                                      pathOnly(),
                                      false,
                                    )
                                  }
                                >
                                  {pathOnly()
                                    ? text().insertPath
                                    : text().insert}
                                </button>
                                <Show when={item.notice() === "refused"}>
                                  <button
                                    type="button"
                                    class="quiet"
                                    onClick={() => void copyPath(item)}
                                  >
                                    {text().copyPath}
                                  </button>
                                </Show>
                              </Show>
                              <Show when={item.notice() === "copyFailed"}>
                                <input
                                  type="text"
                                  readonly
                                  value={item.published()?.receipt.path}
                                  aria-label={text().copyPath}
                                  onFocus={(event) =>
                                    event.currentTarget.select()
                                  }
                                />
                              </Show>
                            </div>
                          </Show>
                          <Show when={item.writing()}>
                            <p role="status">{text().writing}</p>
                          </Show>
                        </div>
                        <Show when={!item.writing()}>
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
                <Show when={canRetry(current())}>
                  <button
                    type="button"
                    class="quiet"
                    onClick={() => void retry(current())}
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
