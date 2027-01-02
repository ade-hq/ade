import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";
import { CoreSilent, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";
import { createPacer } from "../usage/refresh";
import { finishBranchPick } from "./branch-choice";
import { BranchLabel } from "./BranchLabel";
import "./branch-picker.css";

type Reading = Result<"project.branches">;
type Branch = Reading["branches"][number];
type Refresh = NonNullable<Args<"project.branches">["refresh"]>;

export type BranchChoice = { name: string; remote: string | null };

export function offersProjectBranches(client: CoreClient | undefined) {
  return client?.welcome.features.includes("project_branches") === true;
}

function canPrepare(client: CoreClient | undefined) {
  return (
    client?.welcome.features.includes("tasks") &&
    client.welcome.grants.some(
      ({ ops }) => ops.includes("*") || ops.includes("project.branch.prepare"),
    )
  );
}

const branchKey = ({ name, remote }: BranchChoice) =>
  JSON.stringify([remote, name]);
const label = ({ name, remote }: BranchChoice) =>
  remote ? `${name} · ${remote}` : name;

function listTime(value: number) {
  const date = new Date(value);
  return new Intl.DateTimeFormat(strings.locale, {
    timeStyle: "short",
    ...(date.toDateString() === new Date().toDateString()
      ? {}
      : { dateStyle: "short" }),
  }).format(date);
}

export function BranchPicker(props: {
  id: string;
  label: string;
  describedBy?: string;
  projectId: string;
  client: CoreClient | undefined;
  value?: BranchChoice;
  local?: boolean;
  disabled?: boolean;
  onPick: (choice: BranchChoice, ref: string) => void | Promise<void>;
  onBusy?: (busy: boolean) => void;
}) {
  const text = strings.core.branches;
  const [open, setOpen] = createSignal(false);
  const [reading, setReading] = createSignal<Reading>();
  const [searched, setSearched] = createSignal<{
    search: string;
    result: Reading;
  }>();
  const [query, setQuery] = createSignal("");
  const [invalid, setInvalid] = createSignal(false);
  const [working, setWorking] = createSignal<Branch>();
  const [failure, setFailure] = createSignal<string>();
  const [readFailure, setReadFailure] = createSignal<"failed" | "silent">();
  let picker: HTMLDivElement | undefined;
  let searchField: HTMLInputElement | undefined;
  let note: HTMLDivElement | undefined;
  let activePick: symbol | undefined;
  let closedSearch = "";
  const endPick = () => {
    if (!activePick) return;
    activePick = undefined;
    setWorking(undefined);
    props.onBusy?.(false);
  };
  onCleanup(endPick);
  const roomForRows = () => {
    const trigger = document.getElementById(props.id);
    if (!trigger) return;
    const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
    // The search and trigger share a touch target. Reserve three and a half
    // desktop rows, the fixed notices, popup padding, and the frame's outer gap.
    const search = parseFloat(getComputedStyle(trigger).minBlockSize);
    return Math.ceil(search + (3.5 * 3 + 4.5) * rem + 15);
  };
  const positionTrigger = () => {
    if (!window.matchMedia("(min-width: 44rem)").matches) return;
    const trigger = document.getElementById(props.id);
    const room = roomForRows();
    if (!trigger || room === undefined) return;
    const box = trigger.getBoundingClientRect();
    const missing = room - (window.innerHeight - box.bottom);
    if (missing <= 0) return;

    for (let pane = trigger.parentElement; pane; pane = pane.parentElement) {
      const documentScroll = pane === document.scrollingElement;
      const style = getComputedStyle(pane);
      if (!documentScroll && !/auto|scroll/.test(style.overflowY)) continue;
      if (pane.scrollHeight <= pane.clientHeight) continue;
      const top =
        (documentScroll ? 0 : pane.getBoundingClientRect().top) +
        (parseFloat(style.scrollPaddingTop) || 0);
      // The list may stand above the field, but not over the heading there.
      if (box.top - top >= room) return;
      const shift = Math.min(missing, box.top - top);
      if (shift > 0) pane.scrollBy({ top: shift, behavior: "instant" });
      break;
    }
  };
  createEffect(open, (shown) => {
    if (!shown) return;
    const trigger = document.getElementById(props.id);
    const row = picker?.closest(".settings-row, .core-form");
    const alignPopup = () => {
      if (!row || !picker) return;
      const { left, right } = row.getBoundingClientRect();
      picker.style.setProperty("--branch-row-left", `${String(left)}px`);
      picker.style.setProperty("--branch-row-right", `${String(right)}px`);
    };
    const observer = row ? new ResizeObserver(alignPopup) : undefined;
    if (row) {
      alignPopup();
      observer?.observe(row);
      window.addEventListener("resize", alignPopup);
    }
    const tabToSearch = (event: KeyboardEvent) => {
      if (event.key !== "Tab" || event.shiftKey || !searchField) return;
      event.preventDefault();
      event.stopPropagation();
      searchField.focus();
    };
    trigger?.addEventListener("keydown", tabToSearch, true);
    return () => {
      trigger?.removeEventListener("keydown", tabToSearch, true);
      observer?.disconnect();
      window.removeEventListener("resize", alignPopup);
    };
  });
  createEffect(
    () => [props.client, props.projectId] as const,
    () => {
      endPick();
      setReading(undefined);
      setSearched(undefined);
      setFailure(undefined);
      setReadFailure(undefined);
    },
  );
  const searchText = () => query().trim();
  const visibleReading = () => {
    const answer = searched();
    return answer && searchText() === answer.search ? answer.result : reading();
  };
  const selectedKey = () => (props.value ? branchKey(props.value) : "");
  const filtered = createMemo(() => {
    const search = searchText().toLowerCase();
    return (visibleReading()?.branches ?? []).filter(
      (row) =>
        (props.local !== false ||
          row.remote !== null ||
          branchKey(row) === selectedKey()) &&
        (search === "" || label(row).toLowerCase().includes(search)),
    );
  });

  let load: ((refresh?: Refresh) => void) | undefined;
  createEffect(
    () => ({ client: props.client, id: props.projectId, open: open() }),
    ({ client, id, open: shown }) => {
      if (!client || !shown) return;
      let active = true;
      let fullSeq = 0;
      let searchSeq = 0;
      let sub: number | undefined;
      let searchTimer: ReturnType<typeof setTimeout> | undefined;
      let revision = 0;
      const visit = new AbortController();
      const receive = async (
        refresh: Refresh = "none",
        search = "",
        background = false,
      ) => {
        const requested = search ? ++searchSeq : ++fullSeq;
        const current = () =>
          active &&
          (search
            ? requested === searchSeq && search === searchText()
            : requested === fullSeq);
        try {
          const result = await client.request(
            "project.branches",
            {
              project_id: id,
              refresh,
              search,
            },
            undefined,
            {
              read: true,
              background,
              signal: visit.signal,
              slow: () => {
                if (current()) setReadFailure("silent");
              },
            },
          );
          if (!current()) return;
          if (result.revision < revision) {
            if (background) void updates.poke();
            else void receive("none", search);
            return;
          }
          if (search) setSearched({ search, result });
          else setReading(result);
          if (search || !searchText()) setInvalid(false);
          setReadFailure(undefined);
        } catch (error) {
          if (current())
            setReadFailure(error instanceof CoreSilent ? "silent" : "failed");
        }
      };
      const updates = createPacer(0, async () => {
        await receive("none", "", true);
        const search = searchText();
        if (active && search) await receive("none", search, true);
      });
      const unsubscribe = (id: number) => {
        void client
          .request("events.unsubscribe", { sub: id })
          .catch(() => undefined);
      };
      const subscribe = async () => {
        try {
          const { sub: id } = await client.request(
            "events.subscribe",
            {
              topics: ["projects"],
              project_id: props.projectId,
              snapshot: false,
            },
            (result) => {
              sub = result.sub;
            },
          );
          if (!active) {
            unsubscribe(id);
            return;
          }
        } catch {
          if (!active) return;
        }
        void receive("open");
      };
      const stop = client.onEvent((event) => {
        if (!("sub" in event) || event.sub !== sub) return;
        if (event.name === "events.lagged") {
          sub = undefined;
          void subscribe();
        } else if (
          event.name === "project.branches.updated" &&
          event.data.project_id === id
        ) {
          revision = Math.max(revision, event.data.revision);
          void updates.poke();
        }
      });
      load = (refresh = "none") => {
        clearTimeout(searchTimer);
        if (refresh === "none") {
          ++searchSeq;
          searchTimer = setTimeout(() => {
            const search = searchText();
            if (search) void receive("none", search);
          }, 120);
        } else void receive(refresh);
      };
      void subscribe();
      return () => {
        active = false;
        visit.abort();
        updates.stop();
        clearTimeout(searchTimer);
        load = undefined;
        stop();
        if (sub !== undefined) unsubscribe(sub);
      };
    },
  );

  const gone = (row: Branch) =>
    row.gone ? (row.remote ? text.gone(row.remote) : text.notFound) : undefined;
  const selectedGone = () => {
    const row = reading()?.branches.find(
      (row) => branchKey(row) === selectedKey(),
    );
    return row && gone(row);
  };
  const options = createMemo(() => {
    const rows: DropdownOption<string>[] = filtered().map((row) => {
      const value = branchKey(row);
      const selected = value === selectedKey();
      return {
        value,
        label: selected ? label(row) : row.name,
        title: label(row),
        description: gone(row),
        hint:
          gone(row) ??
          ([
            !selected && row.remote,
            row.remote && !row.on_disk && text.fetchOnPick,
          ]
            .filter(Boolean)
            .join(" · ") ||
            undefined),
        disabled: row.gone || !canPrepare(props.client),
      };
    });
    if (props.value && !rows.some(({ value }) => value === selectedKey())) {
      rows.push({
        value: selectedKey(),
        label: label(props.value),
        title: label(props.value),
        disabled: true,
      });
    }
    return rows;
  });

  const choose = async (row: Branch | undefined) => {
    const client = props.client;
    if (
      !client ||
      !canPrepare(client) ||
      !row ||
      row.gone ||
      working() ||
      props.disabled
    )
      return;
    const projectId = props.projectId;
    const request = Symbol();
    activePick = request;
    const stillHere = () =>
      activePick === request &&
      props.client === client &&
      props.projectId === projectId;
    setFailure(undefined);
    setWorking(row);
    props.onBusy?.(true);
    try {
      await finishBranchPick(
        () =>
          client.request("project.branch.prepare", {
            project_id: projectId,
            name: row.name,
            remote: row.remote,
          }),
        (ref) => (stillHere() ? props.onPick(row, ref) : undefined),
        (reason) => {
          if (!stillHere()) return;
          setFailure(
            row.remote
              ? text.fetchFailed(row.name, text.fetchReason(reason, row.remote))
              : reason === "gone"
                ? text.notFound
                : strings.core.errors.git_failed,
          );
        },
      );
    } catch {
      if (stillHere()) setFailure(strings.core.errors.internal);
    } finally {
      if (activePick === request) endPick();
    }
  };

  const warnings = createMemo(() => [
    ...(reading()?.remotes ?? []).flatMap((remote) => {
      if (remote.answered === false) return [text.remoteRefused(remote.name)];
      return remote.cut ? [text.remoteCut(remote.name)] : [];
    }),
    ...(visibleReading()?.cut ? [text.cut] : []),
  ]);

  return (
    <div
      class="branch-picker"
      ref={(element) => (picker = element)}
      onMouseDown={(event) => {
        if (!(event.target instanceof Element)) return;
        const target = event.target;
        if (target.closest(".branch-picker-tools button"))
          event.preventDefault();
        else if (
          (note?.contains(target) || target.closest(".dropdown-sheet-title")) &&
          !target.closest("input")
        ) {
          event.preventDefault();
          note?.focus();
        }
      }}
    >
      <Dropdown
        id={props.id}
        label={props.label}
        describedBy={props.describedBy}
        value={selectedKey()}
        options={options()}
        disabled={props.disabled}
        busy={!!working()}
        cutRow
        allowEmpty={strings.core.pickPolicy.chooseClient}
        minRoomBelow={roomForRows()}
        renderLabel={(option, place) => (
          <BranchLabel name={option.label} place={place} />
        )}
        onOpen={() => {
          positionTrigger();
          setSearched(undefined);
          setOpen(true);
        }}
        onClose={() => {
          closedSearch = searchText();
          setOpen(false);
          setQuery("");
          setInvalid(false);
        }}
        onChange={(key) => {
          // Dropdown closes before it reports the choice, including rows that
          // were found by a search beyond the first page of the catalogue.
          const lookup = (rows?: Branch[]) =>
            rows?.find((row) => branchKey(row) === key);
          const answer = searched();
          const searchedRows =
            answer?.search === closedSearch
              ? answer.result.branches
              : undefined;
          void choose(lookup(searchedRows) ?? lookup(reading()?.branches));
        }}
        note={() => (
          <div
            class="branch-picker-note"
            ref={(element) => (note = element)}
            tabindex="-1"
          >
            <div class="branch-picker-tools">
              <input
                ref={(element) => (searchField = element)}
                type="search"
                aria-label={text.search}
                placeholder={text.search}
                autocomplete="off"
                autocapitalize="none"
                spellcheck={false}
                value={query()}
                onInput={(event) => {
                  setQuery(event.currentTarget.value);
                  setInvalid(false);
                  load?.();
                }}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" || event.isComposing) return;
                  event.preventDefault();
                  const typed = searchText();
                  if (!typed) return;
                  const exact = filtered().filter(
                    (row) =>
                      !row.gone && (row.name === typed || label(row) === typed),
                  );
                  if (exact.length !== 1) {
                    setInvalid(exact.length === 0);
                    return;
                  }
                  if (!canPrepare(props.client)) return;
                  const trigger = document.getElementById(props.id);
                  trigger?.click();
                  trigger?.focus();
                  void choose(exact[0]);
                }}
              />
              <button
                type="button"
                class="ov-button"
                onClick={() => load?.("force")}
              >
                {strings.modelPicker.refresh}
              </button>
            </div>
            <For each={warnings().slice(0, 2)}>
              {(line) => (
                <p class="branch-picker-remote" role="status" translate="no">
                  {line}
                </p>
              )}
            </For>
            <Show
              when={
                invalid() ||
                (searchText() && visibleReading() && !filtered().length)
              }
            >
              <p role="status">{text.notFound}</p>
            </Show>
            <Show when={readFailure()}>
              {(failure) => (
                <p role="status">
                  {failure() === "silent"
                    ? strings.core.noCore.desktop.no_answer[0]
                    : strings.core.errors.git_failed}
                </p>
              )}
            </Show>
          </div>
        )}
        tail={() => (
          <>
            <For each={warnings().slice(2)}>
              {(line) => (
                <p
                  class="branch-picker-remote"
                  data-before-rows
                  role="status"
                  translate="no"
                >
                  {line}
                </p>
              )}
            </For>
            <For each={reading()?.remotes ?? []}>
              {(remote) => {
                const notice = () => {
                  if (
                    remote.answered !== true ||
                    remote.checking ||
                    remote.cut ||
                    remote.asked_at === null
                  )
                    return undefined;
                  return text.listAt(remote.name, listTime(remote.asked_at));
                };
                return (
                  <Show when={notice()}>
                    {(line) => (
                      <p
                        class="branch-picker-remote"
                        role="status"
                        translate="no"
                      >
                        {line()}
                      </p>
                    )}
                  </Show>
                );
              }}
            </For>
          </>
        )}
      />
      <Show when={selectedGone()}>
        {(line) => <p class="muted">{line()}</p>}
      </Show>
      <Show when={working()}>
        {(row) => (
          <Show when={row().remote && !row().on_disk}>
            <p role="status">{text.fetching(row().name, row().remote ?? "")}</p>
          </Show>
        )}
      </Show>
      <Show when={failure()}>
        {(line) => (
          <p role="alert" class="failure">
            {line()}
          </p>
        )}
      </Show>
    </div>
  );
}
