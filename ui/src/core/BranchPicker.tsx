import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";
import { finishBranchPick } from "./branch-choice";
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
  const [query, setQuery] = createSignal("");
  const [invalid, setInvalid] = createSignal(false);
  const [working, setWorking] = createSignal<Branch>();
  const [failure, setFailure] = createSignal<string>();
  const [readFailure, setReadFailure] = createSignal(false);
  let picker: HTMLDivElement | undefined;
  let searchField: HTMLInputElement | undefined;
  const roomForRows = () => {
    const trigger = document.getElementById(props.id);
    if (!trigger) return;
    const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
    // The search and trigger share a touch target. Reserve three and a half
    // desktop rows, the search and popup padding, and the frame's outer gap.
    const search = parseFloat(getComputedStyle(trigger).minBlockSize);
    return Math.ceil(search + (3.5 * 3 + 1.5) * rem + 15);
  };
  const positionTrigger = () => {
    if (!window.matchMedia("(min-width: 44rem)").matches) return;
    const trigger = document.getElementById(props.id);
    const room = roomForRows();
    if (!trigger || room === undefined) return;
    const box = trigger.getBoundingClientRect();
    const missing = room - (window.innerHeight - box.bottom);
    if (missing <= 0 || box.top >= room) return;

    for (let pane = trigger.parentElement; pane; pane = pane.parentElement) {
      const documentScroll = pane === document.scrollingElement;
      const style = getComputedStyle(pane);
      if (!documentScroll && !/auto|scroll/.test(style.overflowY)) continue;
      if (pane.scrollHeight <= pane.clientHeight) continue;
      const top =
        (documentScroll ? 0 : pane.getBoundingClientRect().top) +
        (parseFloat(style.scrollPaddingTop) || 0);
      const shift = Math.min(missing, box.top - top);
      if (shift > 0) pane.scrollBy({ top: shift, behavior: "instant" });
      break;
    }
  };
  createEffect(open, (shown) => {
    if (!shown) return;
    const trigger = document.getElementById(props.id);
    const row = picker?.closest(".merge-policy .settings-row");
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
    () => props.projectId,
    () => {
      setReading(undefined);
      setFailure(undefined);
      setReadFailure(false);
    },
  );
  const selectedKey = () => (props.value ? branchKey(props.value) : "");
  const filtered = createMemo(() => {
    const search = query().trim().toLowerCase();
    return (reading()?.branches ?? []).filter(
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
      let seq = 0;
      let sub: number | undefined;
      let searchTimer: ReturnType<typeof setTimeout> | undefined;
      let revision = 0;
      const receive = async (refresh: Refresh = "none") => {
        const requested = ++seq;
        const search = query().trim();
        try {
          const result = await client.request("project.branches", {
            project_id: id,
            refresh,
            search,
          });
          if (!active || requested !== seq) return;
          if (result.revision < revision) {
            void receive();
            return;
          }
          setReading(result);
          setReadFailure(false);
        } catch {
          if (active && requested === seq) setReadFailure(true);
        }
      };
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
          void receive();
        }
      });
      load = (refresh = "none") => {
        clearTimeout(searchTimer);
        if (refresh === "none")
          searchTimer = setTimeout(() => void receive(), 120);
        else void receive(refresh);
      };
      void subscribe();
      return () => {
        active = false;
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
    const stillHere = () =>
      props.client === client && props.projectId === projectId;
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
      setWorking(undefined);
      props.onBusy?.(false);
    }
  };

  return (
    <div class="branch-picker" ref={(element) => (picker = element)}>
      <Dropdown
        id={props.id}
        label={props.label}
        describedBy={props.describedBy}
        value={selectedKey()}
        options={options()}
        disabled={props.disabled}
        busy={!!working()}
        cutRow
        minRoomBelow={roomForRows()}
        onOpen={() => {
          positionTrigger();
          setQuery("");
          setInvalid(false);
          setOpen(true);
        }}
        onClose={() => setOpen(false)}
        onChange={(key) =>
          void choose(filtered().find((row) => branchKey(row) === key))
        }
        note={() => (
          <div class="branch-picker-note">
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
                  const typed = query().trim();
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
            <Show
              when={
                invalid() || (query().trim() && reading() && !filtered().length)
              }
            >
              <p role="status">{text.notFound}</p>
            </Show>
            <Show when={readFailure()}>
              <p role="status">{strings.core.errors.git_failed}</p>
            </Show>
            <Show when={reading()?.cut}>
              <p role="status">{text.cut}</p>
            </Show>
          </div>
        )}
        tail={() => (
          <For each={reading()?.remotes ?? []}>
            {(remote) => {
              const notice = () => {
                if (remote.answered === false)
                  return text.remoteRefused(remote.name);
                if (
                  remote.answered !== true ||
                  remote.checking ||
                  remote.asked_at === null
                )
                  return undefined;
                const time = text.listAt(
                  remote.name,
                  listTime(remote.asked_at),
                );
                return remote.cut
                  ? `${time} · ${text.remoteCut(remote.name)}`
                  : time;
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
