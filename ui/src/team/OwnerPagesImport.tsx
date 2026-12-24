import { For, Show, createSignal, createUniqueId, onCleanup } from "solid-js";
import { pickFolder, pickOwnerPagesFile } from "../accounts/folderPicker";
import { createAnswerView } from "../core/parts";
import { CoreError, prepareOperation, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import { strings } from "../strings";

const text = strings.ownerPages;
type Preview = Result<"owner_pages.import_preview">;
type Receipt = Result<"owner_pages.import_confirm">;

export function OwnerPagesImport(props: {
  client(): CoreClient | undefined;
  project: string;
  projectName: string;
}) {
  const [open, setOpen] = createSignal(false);
  const [decision, setDecision] = createSignal("");
  const [proposals, setProposals] = createSignal("");
  const [journal, setJournal] = createSignal("");
  const [absent, setAbsent] = createSignal(false);
  const [preview, setPreview] = createSignal<Preview>();
  const [summary, setSummary] = createSignal<Receipt>();
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const answer = createAnswerView(problem, busy);
  const issues = createAnswerView(() => preview()?.issues.length, busy);
  const [pending, setPending] =
    createSignal<
      ReturnType<typeof prepareOperation<"owner_pages.import_confirm">>
    >();
  const title = createUniqueId();
  let panel: HTMLDialogElement | undefined;
  let active = true;

  function clearPreview() {
    const id = preview()?.preview_id;
    setPreview(undefined);
    if (id)
      void props
        .client()
        ?.request("owner_pages.import_cancel", {
          project_id: props.project,
          preview_id: id,
        })
        .catch(() => undefined);
  }
  onCleanup(() => {
    active = false;
    clearPreview();
  });

  function close() {
    if (busy() || pending()) return;
    clearPreview();
    panel?.close();
    setOpen(false);
  }

  async function pick(kind: "decisions" | "proposals" | "journal") {
    try {
      const path =
        kind === "proposals"
          ? await pickFolder(text.proposalFolder)
          : await pickOwnerPagesFile(
              kind === "decisions" ? text.decisionFile : text.journalFile,
            );
      if (!path || !active) return;
      clearPreview();
      if (kind === "decisions") setDecision(path);
      else if (kind === "proposals") setProposals(path);
      else {
        setJournal(path);
        setAbsent(false);
      }
      setProblem("");
    } catch {
      if (!active) return;
      answer.pressed(kind);
      setProblem(text.pickFailed);
    }
  }

  async function inspect() {
    const live = props.client();
    if (!live || busy()) return;
    answer.pressed();
    clearPreview();
    setSummary(undefined);
    setBusy(true);
    setProblem("");
    const choices = {
      project_id: props.project,
      ...(decision() ? { decision_file: decision() } : {}),
    };
    const args: Args<"owner_pages.import_preview"> = proposals()
      ? journal()
        ? {
            ...choices,
            proposal_folder: proposals(),
            verdict_journal: journal(),
          }
        : { ...choices, proposal_folder: proposals(), no_verdict_journal: true }
      : { project_id: props.project, decision_file: decision() };
    try {
      const result = await live.request("owner_pages.import_preview", args);
      if (active) setPreview(result);
      else if (result.preview_id) {
        void live
          .request("owner_pages.import_cancel", {
            project_id: props.project,
            preview_id: result.preview_id,
          })
          .catch(() => undefined);
      }
    } catch (error) {
      if (active) {
        const source =
          error instanceof CoreError && error.payload.details.source_kind;
        setProblem(
          source === "decisions"
            ? text.decisionsImported
            : source === "proposals"
              ? text.proposalsImported
              : text.previewFailed,
        );
      }
    } finally {
      if (active) setBusy(false);
    }
  }

  async function confirm() {
    const live = props.client();
    const id = preview()?.preview_id;
    if (!live || !id || busy()) return;
    answer.pressed();
    const operation =
      pending() ??
      prepareOperation("owner_pages.import_confirm", {
        project_id: props.project,
        preview_id: id,
      });
    setPending(() => operation);
    setBusy(true);
    setProblem("");
    try {
      const result = await operation.attempt(live);
      if (!active) return;
      setPending(undefined);
      setPreview(undefined);
      setSummary(result);
    } catch (error) {
      if (!active) return;
      if (error instanceof CoreError) {
        setPending(undefined);
        clearPreview();
        setProblem(text.importChanged);
      } else setProblem(text.importRetry);
    } finally {
      if (active) setBusy(false);
    }
  }

  const hold = () => busy() || Boolean(pending());
  const refusal = (control?: string) => (
    <Show when={answer.at(control) && problem()}>
      <p class="press-answer" role="alert" ref={answer.place}>
        {problem()}
      </p>
    </Show>
  );
  return (
    <>
      <button
        class="owner-page-button"
        type="button"
        disabled={!props.client()}
        onClick={() => {
          setOpen(true);
          queueMicrotask(() => panel?.showModal());
        }}
      >
        {text.importTitle}
      </button>
      <Show when={open()}>
        <dialog
          ref={(element) => {
            panel = element;
          }}
          class="owner-page-dialog"
          aria-labelledby={title}
          onCancel={(event) => {
            event.preventDefault();
            close();
          }}
        >
          <div class="owner-pages-stack">
            <header>
              <h2 id={title}>{text.importTitle}</h2>
              <p>{props.projectName}</p>
            </header>
            <fieldset class="owner-pages-stack" disabled={hold()}>
              <legend>{text.importSources}</legend>
              <For
                each={
                  [
                    [
                      "decisions",
                      text.decisionFile,
                      decision,
                      () => setDecision(""),
                    ],
                    [
                      "proposals",
                      text.proposalFolder,
                      proposals,
                      () => {
                        setProposals("");
                        setJournal("");
                        setAbsent(false);
                      },
                    ],
                    [
                      "journal",
                      text.journalFile,
                      journal,
                      () => setJournal(""),
                    ],
                  ] as const
                }
              >
                {([kind, label, path, reset]) => (
                  <Show when={kind !== "journal" || !!proposals()}>
                    <div class="owner-pages-stack tight">
                      <div class="owner-pages-row">
                        <button
                          type="button"
                          class="owner-page-button"
                          onClick={() => void pick(kind)}
                        >
                          {label}
                        </button>
                        <Show when={path()}>
                          <button
                            type="button"
                            class="owner-page-button"
                            onClick={() => {
                              reset();
                              clearPreview();
                            }}
                          >
                            {text.clear}
                          </button>
                        </Show>
                      </div>
                      {refusal(kind)}
                      <Show
                        when={path()}
                        fallback={
                          <span class="muted">{text.sourceAbsent}</span>
                        }
                      >
                        <span class="owner-page-path">{path()}</span>
                      </Show>
                    </div>
                  </Show>
                )}
              </For>
              <Show when={proposals() && !journal()}>
                <label class="owner-pages-row">
                  <input
                    type="checkbox"
                    checked={absent()}
                    onChange={(event) => {
                      setAbsent(event.currentTarget.checked);
                      clearPreview();
                    }}
                  />
                  {text.noJournal}
                </label>
              </Show>
            </fieldset>
            <Show when={preview()}>
              {(data) => (
                <section class="owner-pages-stack" aria-label={text.preview}>
                  <p>
                    {text.importCounts(
                      data().counts.decisions,
                      data().counts.proposals,
                      data().counts.excluded_proposals,
                      data().counts.media_count,
                    )}
                  </p>
                  <p>
                    {text.importBytes(
                      Math.ceil(data().counts.media_bytes / 1024),
                    )}
                  </p>
                  <p class="muted">{text.importScope}</p>
                  <ul class="owner-pages-import-list">
                    <For each={data().candidates}>
                      {(item) => (
                        <li>
                          <strong>{item.title}</strong>
                          <span class="owner-pages-meta">
                            {item.kind === "proposal"
                              ? `${item.area} · ${text.round} ${item.round} · ${text.importMedia(item.media_count, Math.ceil(item.media_bytes / 1024))}`
                              : `${item.date} · ${item.topics.join(", ")} · ${item.legacy_id}${item.replaces_legacy_id ? ` ← ${item.replaces_legacy_id}` : ""}`}
                          </span>
                        </li>
                      )}
                    </For>
                  </ul>
                  <Show when={data().issues.length > 0}>
                    <div
                      role="alert"
                      class="owner-pages-stack press-answer"
                      ref={issues.place}
                    >
                      <p>{text.importIssues}</p>
                      <ul class="owner-pages-import-list">
                        <For each={data().issues}>
                          {(issue) => (
                            <li>
                              {text.sourceNames[issue.source]}{" "}
                              {issue.line ?? issue.card_id ?? ""}
                              {issue.media_index === undefined
                                ? ""
                                : ` · ${text.attachment} ${issue.media_index + 1}`}
                              {" · "}
                              {text.issues[issue.reason]}
                            </li>
                          )}
                        </For>
                      </ul>
                      <Show when={data().more_issues}>
                        <p>{text.moreIssues}</p>
                      </Show>
                    </div>
                  </Show>
                </section>
              )}
            </Show>
            <Show when={summary()}>
              {(receipt) => (
                <p role="status">
                  {text.importComplete(
                    receipt().imported_decisions,
                    receipt().imported_proposals,
                    receipt().imported_media,
                  )}
                </p>
              )}
            </Show>
            <div class="owner-pages-row">
              <button
                type="button"
                class="owner-page-button"
                disabled={hold()}
                onClick={close}
              >
                {text.close}
              </button>
              <Show
                when={preview()?.preview_id}
                fallback={
                  <button
                    type="button"
                    class="owner-page-button owner-page-primary"
                    disabled={
                      hold() ||
                      (!decision() && !proposals()) ||
                      (!!proposals() && !journal() && !absent())
                    }
                    onClick={() => void inspect()}
                  >
                    {busy() ? text.loading : text.preview}
                  </button>
                }
              >
                <button
                  type="button"
                  class="owner-page-button owner-page-primary"
                  disabled={busy()}
                  onClick={() => void confirm()}
                >
                  {busy()
                    ? text.saving
                    : pending()
                      ? text.retrySave
                      : text.confirmImport}
                </button>
              </Show>
            </div>
            {refusal()}
          </div>
        </dialog>
      </Show>
    </>
  );
}
