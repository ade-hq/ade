// ADE-1206: a file dropped on the desktop window or a picture pasted into a terminal. The window's part is a
// stand-in here: it sends the page what app/src-tauri/src/window_drop.rs sends
// and serves the last drop once, by its id, as that module does.
import { expect, test, type Page } from "@playwright/test";
import type { Args } from "../src/ipc/wire";
import type {
  Common_TaskDetail,
  Common_task_update_args,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  epoch,
  leadRole,
  roles,
  teamId,
  teamProject,
  terminals,
} from "./support/control-core";

type Put = Args<"attachment.put">;
type Dropped = {
  name: string;
  /** The file's bytes in base64; none for an entry the window refuses. */
  data?: string;
  /** A declared size for a file the page must refuse before reading its bytes. */
  size?: number;
  refused?: "folder" | "unreadable" | "large";
  /** Named as a file, then its bytes cannot be read. */
  fail?: boolean;
};
type Call = {
  command: string;
  keys: string[];
  index?: number;
  offset?: number;
};
type DropProbe = {
  over(x: number, y: number): void;
  leave(): void;
  drop(x: number, y: number, files: Dropped[], hold?: boolean): void;
  releaseClaim(): void;
  restart(): void;
  stream: number;
  detached: number[];
  holdResize(): void;
  resizePending: boolean;
  releaseResize(): void;
  holdFinish(): void;
  releaseFinish(): void;
  holdNextSnapshot(): void;
  refuseNextBegin(): void;
  releaseSnapshot(): void;
  loseSnapshot(): void;
  requests: Put[];
  moves: Common_task_update_args[];
  keys: string[];
  calls: Call[];
};
type WindowProbe = Window & { dropProbe: DropProbe };
type Setup = FixtureBuild & {
  phone: boolean;
  project: typeof teamProject;
  terminal: (typeof terminals)[number];
  second?: (typeof terminals)[number];
  roles: typeof roles;
  tasks: Common_TaskDetail[];
  epoch: string;
  at: string;
};

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let stream = 0;
  let holdResize = false;
  let resize: { id: number; size: Args<"terminal.resize"> } | undefined;
  let holdFinish = false;
  let finish: (() => void) | undefined;
  let snapshot: (() => void) | undefined;
  let holdSnapshot = false;
  let refuseBegin = false;
  let ev = 1;
  let seq = 0;
  let taskSubs = 0;
  const subscriptions = new Map<string, number>();
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  let terminal = setup.terminal;
  const listed = () => (setup.second ? [terminal, setup.second] : [terminal]);
  const screen = enc.encode("\x1b[?2004hCodex fixture\r\n");
  const requests: Put[] = [];
  const moves: Common_task_update_args[] = [];
  const keys: string[] = [];
  const calls: Call[] = [];
  let files: { name: string; size: number }[] = [];
  let uploads = 0;
  const fileId = "01a254bc-f780-7000-8000-5eed00000011";

  // The window's side of a drop: one channel, the last drop, claimed once.
  const part = 16;
  let dropChannel: ((message: unknown) => void) | undefined;
  let dropIndex = 0;
  let drops = 0;
  let last: { id: string; files: Dropped[]; hold: boolean } | undefined;
  const claimed = new Map<string, Dropped[]>();
  let releaseClaim = () => {};
  const signal = (message: object) =>
    dropChannel?.({ index: dropIndex++, message });
  const bytes = (file: Dropped) =>
    Uint8Array.from(atob(file.data ?? ""), (char) => char.charCodeAt(0));

  const send = (frame: object) => {
    const payload = enc.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const publish = (name: string, data: object, sub = 1) =>
    send({ t: "evt", sub, ev: ++ev, name, data });
  const refuse = (id: number, reason: string) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code: "conflict",
        message: reason,
        retryable: false,
        admitted: false,
        details: { reason },
      },
    });
  const core = {
    version: setup.build,
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.terminal.created_at,
    build: setup.build,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    limits,
    store: {
      state: "ok",
      schema_version: 16,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: null },
    git: { available: true, version: null },
    projects_root: "/projects",
  };

  function attachment(id: number, args: Put) {
    requests.push(args);
    switch (args.action) {
      case "begin": {
        if (refuseBegin) {
          refuseBegin = false;
          return refuse(id, "attachment_total_size");
        }
        files = args.files;
        const suffix = (100 + ++uploads).toString().padStart(12, "0");
        return reply(id, { upload_id: `01a254bc-f780-7000-8000-${suffix}` });
      }
      case "part":
        return reply(id, { next_offset: args.offset + atob(args.data).length });
      case "finish": {
        const file = files[args.index];
        if (!file) return refuse(id, "attachment_expired");
        const publishFile = () =>
          reply(id, {
            ...file,
            file_id: fileId,
            media_type: "image/png",
            path: `/projects/payments/.adehq/attachments/attachment-${fileId}.png`,
          });
        if (!holdFinish) return publishFile();
        holdFinish = false;
        finish = publishFile;
        return;
      }
      case "insert":
        return reply(id, { written: 98 });
      case "cancel":
        return reply(id, {});
    }
  }

  function moved(id: number, update: Common_task_update_args) {
    moves.push(update);
    const ref = update as unknown as { task_id: string };
    const found = setup.tasks.find((task) => task.id === ref.task_id);
    if (!found?.board) return refuse(id, "not_found");
    if (update.board?.status) found.board.status = update.board.status;
    const sub = subscriptions.get(found.project_id);
    if (sub)
      publish(
        "task.updated",
        {
          task: found,
          event: {
            n: ++seq,
            task_id: found.id,
            project_id: found.project_id,
            kind: "updated",
            by: { kind: "owner" },
            at: setup.at,
            data: { board: found.board },
          },
        },
        sub,
      );
    return reply(id, { task: found });
  }

  const probe: DropProbe = {
    over: (x, y) => signal({ kind: "over", x, y }),
    leave: () => signal({ kind: "leave" }),
    drop(x, y, dropped, hold = false) {
      const id = `drop-${++drops}`;
      last = { id, files: dropped, hold };
      signal({ kind: "drop", x, y, drop: id, count: dropped.length });
    },
    releaseClaim: () => releaseClaim(),
    restart() {
      terminal = { ...terminal, generation: terminal.generation + 1 };
      publish("terminal.updated", { terminal });
    },
    get stream() {
      return stream;
    },
    detached: [],
    holdResize() {
      holdResize = true;
    },
    get resizePending() {
      return resize !== undefined;
    },
    holdFinish() {
      holdFinish = true;
    },
    releaseFinish() {
      if (!finish) throw new Error("Expected a pending upload");
      finish();
      finish = undefined;
    },
    holdNextSnapshot() {
      holdSnapshot = true;
    },
    refuseNextBegin() {
      refuseBegin = true;
    },
    releaseSnapshot() {
      if (!snapshot) throw new Error("Expected a pending replacement snapshot");
      snapshot();
      snapshot = undefined;
    },
    loseSnapshot() {
      if (!snapshot) throw new Error("Expected a pending replacement snapshot");
      snapshot = undefined;
      send({
        t: "evt",
        name: "stream.ended",
        stream,
        data: { reason: "revoked", final_seq: 0 },
      });
    },
    releaseResize() {
      if (!resize) throw new Error("Expected a terminal resize");
      const {
        id,
        size: { cols, rows },
      } = resize;
      resize = undefined;
      terminal = { ...terminal, size: { cols, rows } };
      send({
        t: "evt",
        name: "stream.resized",
        stream,
        data: { seq: screen.length, cols, rows },
      });
      reply(id, { size: terminal.size });
    },
    requests,
    moves,
    keys,
    calls,
  };

  async function desktop(command: string, args: unknown) {
    const given = args as {
      channel?: { id: number };
      drop?: string;
      index?: number;
      offset?: number;
    };
    calls.push({
      command,
      keys: Object.keys(given).sort(),
      ...(given.index === undefined ? {} : { index: given.index }),
      ...(given.offset === undefined ? {} : { offset: given.offset }),
    });
    switch (command) {
      case "window_watch_drops":
        dropChannel = callbacks.get(given.channel?.id ?? 0);
        dropIndex = 0;
        last = undefined;
        claimed.clear();
        return null;
      case "window_drop_claim": {
        const offered = last;
        if (!offered || offered.id !== given.drop)
          throw new Error("The dropped files are not available");
        last = undefined;
        if (offered.hold)
          await new Promise<void>((resolve) => {
            releaseClaim = resolve;
          });
        claimed.set(offered.id, offered.files);
        return offered.files.map((file) =>
          file.refused
            ? { name: file.name, refused: file.refused }
            : { name: file.name, size: file.size ?? bytes(file).length },
        );
      }
      case "window_drop_read": {
        const file = claimed.get(given.drop ?? "")?.[given.index ?? -1];
        if (!file || file.refused || file.fail)
          throw new Error("The dropped files are not available");
        const offset = given.offset ?? 0;
        return bytes(file).slice(offset, offset + part).buffer;
      }
      default:
        claimed.delete(given.drop ?? "");
        return null;
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    dropProbe: probe,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        if (
          command.startsWith("window_drop_") ||
          command === "window_watch_drops"
        )
          return desktop(command, args);
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          index = 0;
          subscriptions.clear();
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          dec.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          id: number;
          op: string;
          args: Record<string, unknown>;
        };
        const { t, id, op } = frame;
        if (t === "hello")
          return send({
            t: "welcome",
            protocol: 1,
            core,
            limits,
            features: ["agents", "accounts", "attachments", "tasks"],
            principal: setup.phone
              ? { kind: "phone", via: "phone-session" }
              : { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        if (t !== "req") return null;
        switch (op) {
          case "core.status":
            return reply(id, status);
          case "events.subscribe": {
            const topics = frame.args.topics;
            const project = frame.args.project_id;
            let sub = 1;
            if (
              Array.isArray(topics) &&
              topics.includes("tasks") &&
              typeof project === "string"
            ) {
              sub = 100 + ++taskSubs;
              subscriptions.set(project, sub);
            }
            return reply(id, {
              sub,
              cursor: { epoch: setup.epoch, ev },
              snapshot: {
                core: status,
                projects: [setup.project],
                roles: setup.roles,
                terminals: listed(),
                operations: [],
                worktrees: [],
                accounts: [],
              },
            });
          }
          case "events.unsubscribe":
            return reply(id, {});
          case "terminal.list":
            return reply(id, { terminals: listed() });
          case "role.list":
            return reply(id, { roles: setup.roles });
          case "worktree.list":
            return reply(id, { worktrees: [] });
          case "account.list":
            return reply(id, { accounts: [] });
          case "task.list":
            return reply(id, { tasks: setup.tasks, next: null });
          case "task.get": {
            const ref = frame.args.task as { task_id: string };
            const task = setup.tasks.find((task) => task.id === ref.task_id);
            return task ? reply(id, { task }) : refuse(id, "not_found");
          }
          case "task.events":
            return reply(id, { events: [], next: null });
          case "mail.list":
            return reply(id, { messages: [], next: null });
          case "task.update":
            return moved(id, frame.args as Common_task_update_args);
          case "terminal.attach": {
            const attached = listed().find(
              (tab) => tab.id === frame.args.terminal_id,
            );
            if (!attached) return refuse(id, "not_found");
            ++stream;
            reply(id, {
              stream,
              mode: "control",
              mode_used: "snapshot",
              generation: attached.generation,
              state: attached.state,
              size: attached.size,
              output_epoch: setup.epoch,
              seq_head: screen.length,
            });
            const snapshotStream = stream;
            const deliver = () => {
              send({
                t: "evt",
                stream: snapshotStream,
                name: "stream.snapshot",
                data: {
                  snap: 1,
                  seq: screen.length,
                  generation: attached.generation,
                  ...attached.size,
                  encoding: "vt-replay-1",
                  bytes: screen.length,
                },
              });
              const message = new Uint8Array(17 + screen.length);
              message[0] = 1;
              const header = new DataView(message.buffer, 1);
              header.setUint8(0, 2);
              header.setUint8(1, 1);
              header.setUint32(4, snapshotStream);
              header.setBigUint64(8, BigInt(screen.length));
              message.set(screen, 17);
              channel?.({ index: index++, message });
            };
            if (finish || holdSnapshot) snapshot = deliver;
            else deliver();
            holdSnapshot = false;
            return null;
          }
          case "terminal.input": {
            const typed = atob((frame.args as { data: string }).data);
            keys.push(typed);
            return reply(id, { written: typed.length });
          }
          case "terminal.resize":
            if (holdResize) {
              holdResize = false;
              resize = { id, size: frame.args as Args<"terminal.resize"> };
              return null;
            }
            return reply(id, { size: terminal.size });
          case "terminal.detach":
            probe.detached.push(Number(frame.args.stream));
            return reply(id, {});
          case "attachment.put":
            attachment(id, frame.args as unknown as Put);
            return null;
          default:
            return refuse(id, "unsupported");
        }
      },
    },
  });
}

const copy = {
  en: {
    prompt: "Drop to attach",
    folder: "A folder cannot be attached",
    unreadable: "Could not read the file",
    restarted: "The agent was restarted. Attach the file again",
    inserted:
      "Attachment added to the input line. Send your message to the agent",
    retry: "Try again",
    cancel: "Remove attachment",
    otherTab:
      "Another agent's tab still has an attachment. Insert or remove it there, then try again.",
  },
  ru: {
    prompt: "Отпустите, чтобы прикрепить",
    folder: "Папку прикрепить нельзя",
    unreadable: "Не удалось прочитать файл",
    restarted: "Агент перезапущен. Прикрепите файл ещё раз",
    inserted: "Вложение добавлено в строку ввода. Отправьте сообщение агенту",
    retry: "Повторить",
    cancel: "Убрать вложение",
    otherTab:
      "Во вкладке другого агента осталось вложение. Вставьте или уберите его там, потом повторите.",
  },
} as const;
type Language = keyof typeof copy;

const png =
  "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC";
const photo: Dropped = { name: "photo.png", data: png };
const secondId = "01a254bc-f780-7002-8002-5eed00000005";
const notes: Dropped = { name: "notes.txt", data: btoa("notes for the agent") };
const at = "2026-12-15T10:00:00.000Z";

function task(
  n: number,
  title: string,
  status: "backlog" | "todo",
): Common_TaskDetail {
  return {
    id: `01a254bc-f780-7008-8008-${String(n).padStart(12, "0")}`,
    project_id: teamId,
    key: `PAY-${n}`,
    title,
    kind: "implementation",
    state: "open",
    step: "pm",
    status: "waiting",
    board: {
      status,
      position: n * 1024,
      assignees: [],
      labels: [],
      sprint_id: null,
      archived_at: null,
    },
    comment_count: 0,
    holder: null,
    parent_id: null,
    worktree_id: null,
    branch: null,
    head: null,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "none",
    outcome: null,
    created_at: at,
    updated_at: at,
    body: "",
    words: [],
    max_review_rounds: 2,
    created_by: { kind: "owner" },
    assignments: [],
    reviews: [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
  };
}

async function open(
  page: Page,
  language: Language,
  mode: "codex" | "shell" | "phone" | "claude_code" | "two-tabs" = "codex",
) {
  const base = terminals[0]!;
  const shell = mode === "shell";
  const phone = mode === "phone";
  const twoTabs = mode === "two-tabs";
  const client = mode === "claude_code" ? "claude_code" : "codex";
  await page.setViewportSize(
    phone || twoTabs
      ? { width: 390, height: 844 }
      : { width: 1440, height: 900 },
  );
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  await addCoreBridge<Setup>(page, bridge, {
    phone,
    project: teamProject,
    epoch,
    at,
    tasks: [
      task(1, "Show refunds in the payment history", "backlog"),
      task(2, "Add a receipt search field", "todo"),
    ],
    terminal: {
      ...base,
      state: "running",
      ...(shell
        ? { shell: { program: "/bin/bash", args: [] }, accounts: [] }
        : {}),
      agent: shell
        ? undefined
        : {
            ...base.agent!,
            client,
            state: "waiting_input",
            session: { ...base.agent!.session, client },
          },
    },
    second: twoTabs
      ? {
          ...base,
          id: secondId,
          title: "Лид",
          title_user: "Лид",
          position: 1,
          agent: { ...base.agent!, role_id: leadRole, state: "waiting_input" },
        }
      : undefined,
    roles: shell
      ? roles.filter((role) => role.terminal_id !== base.id)
      : roles.map((role) => {
          if (twoTabs && role.id === leadRole)
            return { ...role, terminal_id: secondId, state: "waiting_input" };
          return role.terminal_id === base.id ? { ...role, client } : role;
        }),
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached");
  await commands(page, "window_watch_drops", 1);
}

const typed = (page: Page) =>
  page.evaluate(() => (window as unknown as WindowProbe).dropProbe.keys);
const over = (page: Page, point: { x: number; y: number }) =>
  page.evaluate(
    ({ x, y }) => (window as unknown as WindowProbe).dropProbe.over(x, y),
    point,
  );
const drop = (
  page: Page,
  point: { x: number; y: number },
  files: Dropped[],
  hold = false,
) =>
  page.evaluate(
    ({ x, y, files, hold }) =>
      (window as unknown as WindowProbe).dropProbe.drop(x, y, files, hold),
    { ...point, files, hold },
  );
const calls = (page: Page, command: string) =>
  page.evaluate(
    (command) =>
      (window as unknown as WindowProbe).dropProbe.calls.filter(
        (call) => call.command === command,
      ),
    command,
  );
const commands = (page: Page, command: string, times: number) =>
  expect
    .poll(async () => (await calls(page, command)).length, {
      message: `${command} was called ${times} times`,
    })
    .toBe(times);
const requests = (page: Page) =>
  page.evaluate(() => (window as unknown as WindowProbe).dropProbe.requests);
const sent = (page: Page, action: Put["action"], times: number) =>
  expect
    .poll(
      async () =>
        (await requests(page)).filter((args) => args.action === action).length,
      { message: `attachment.put ${action} was sent ${times} times` },
    )
    .toBe(times);

/** The middle of a region, in the page's own pixels. */
async function middle(page: Page, selector: string) {
  const box = await page.locator(selector).boundingBox();
  if (!box) throw new Error(`${selector} is not on the page`);
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}
const terminalHalf = ".role-view-terminal";
const dialogueHalf = ".role-view-dialogue";
const prompt = (page: Page) => page.locator(".owner-attachment-drop");
const rows = (page: Page) => page.locator(".owner-attachment-row");
/** Outside every terminal: the window's top edge. */
const elsewhere = { x: 720, y: 4 };

const bothEngines = {
  type: "why-engines",
  description:
    "the window is WebKit on Linux and macOS and Chromium on Windows, and a drop is for all three",
};
const bothLanguages = {
  type: "why-languages",
  description:
    "the prompt is named in Russian and in English, and each has its 1440 frame",
};

for (const language of ["ru", "en"] as const) {
  test(
    `a file held over the agent's terminal shows the prompt in ${language} and the drop attaches it without Enter`,
    {
      annotation: [bothEngines, bothLanguages],
    },
    async ({ page }, info) => {
      const words = copy[language];
      await open(page, language);
      const point = await middle(page, terminalHalf);
      await over(page, point);
      await expect(prompt(page)).toHaveText(words.prompt);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`${language}-drop-1440.png`),
        animations: "disabled",
      });
      // Off the terminal the frame goes, and comes back over it.
      await over(page, elsewhere);
      await expect(prompt(page)).toHaveCount(0);
      await over(page, point);
      await expect(prompt(page)).toBeVisible();

      await drop(page, point, [photo]);
      await expect(prompt(page)).toHaveCount(0);
      await expect(
        page.locator(".owner-attachments").getByText(words.inserted, {
          exact: true,
        }),
      ).toBeVisible();
      await expect(rows(page)).toHaveCount(0);

      const all = await requests(page);
      expect(all.map((args) => args.action)).toEqual([
        "begin",
        "part",
        "finish",
        "insert",
      ]);
      const [begin, part, , insert] = all;
      if (begin?.action !== "begin" || part?.action !== "part")
        throw new Error("The upload did not begin with its file");
      expect(begin.files).toEqual([
        { name: "photo.png", size: atob(png).length },
      ]);
      expect(part.data).toBe(png);
      if (insert?.action !== "insert") throw new Error("Nothing was inserted");
      expect(insert.explicit).toBeUndefined();
      // Nothing was typed into the terminal: the person sends the line.
      expect(await typed(page)).toEqual([]);

      // The page named the drop by its id, an index and an offset, and no path.
      expect(await calls(page, "window_drop_claim")).toEqual([
        { command: "window_drop_claim", keys: ["drop"] },
      ]);
      const reads = await calls(page, "window_drop_read");
      expect(reads.map((call) => call.offset)).toEqual(
        Array.from(
          { length: Math.ceil(atob(png).length / 16) },
          (_, index) => index * 16,
        ),
      );
      for (const call of reads)
        expect(call).toMatchObject({
          index: 0,
          keys: ["drop", "index", "offset"],
        });
      await commands(page, "window_drop_release", 1);
    },
  );
}

test(
  "held over anything else the window shows nothing and a drop there claims nothing",
  { annotation: bothEngines },
  async ({ page, context }) => {
    await open(page, "en");
    const point = await middle(page, terminalHalf);
    await over(page, elsewhere);
    await drop(page, elsewhere, [photo]);
    // The terminal's own frame shows that the page has taken both in.
    await over(page, point);
    await expect(prompt(page)).toBeVisible();
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.leave(),
    );
    await expect(prompt(page)).toHaveCount(0);
    expect(await calls(page, "window_drop_claim")).toEqual([]);
    expect(await requests(page)).toEqual([]);
    await expect(rows(page)).toHaveCount(0);

    // A terminal without an agent has no «Прикрепить», so it takes no file.
    const shell = await context.newPage();
    await open(shell, "en", "shell");
    const inShell = await middle(shell, terminalHalf);
    await over(shell, inShell);
    await drop(shell, inShell, [photo]);
    await over(shell, elsewhere);
    await shell.evaluate(
      () => new Promise((resolve) => requestAnimationFrame(resolve)),
    );
    await expect(prompt(shell)).toHaveCount(0);
    expect(await calls(shell, "window_drop_claim")).toEqual([]);
    expect(await requests(shell)).toEqual([]);
  },
);

test(
  "beside the dialogue only the terminal half takes the drop, also when the shell reports a scaled point",
  { annotation: bothEngines },
  async ({ browser }, info) => {
    // A display at twice the density: the window gives the page's own pixels.
    const context = await browser.newContext({
      baseURL: info.project.use.baseURL,
      colorScheme: "dark",
      locale: "ru-RU",
      viewport: { width: 1440, height: 900 },
      deviceScaleFactor: 2,
    });
    try {
      const page = await context.newPage();
      await open(page, "en");
      expect(await page.evaluate(() => devicePixelRatio)).toBe(2);
      await expect(page.locator(dialogueHalf)).toBeVisible();
      const inTerminal = await middle(page, terminalHalf);
      const inDialogue = await middle(page, dialogueHalf);
      expect(inDialogue.x).toBeGreaterThan(inTerminal.x);

      await over(page, inTerminal);
      await expect(prompt(page)).toBeVisible();
      await over(page, inDialogue);
      await expect(prompt(page)).toHaveCount(0);
      await drop(page, inDialogue, [photo]);
      await over(page, inTerminal);
      await expect(prompt(page)).toBeVisible();
      expect(await calls(page, "window_drop_claim")).toEqual([]);

      await drop(page, inTerminal, [photo]);
      await sent(page, "insert", 1);
      await commands(page, "window_drop_claim", 1);
    } finally {
      await context.close();
    }
  },
);

test(
  "several dropped files go through one begin, a folder and an unreadable file get their words",
  { annotation: bothEngines },
  async ({ context }, info) => {
    for (const language of ["ru", "en"] as const) {
      const words = copy[language];
      const page = await context.newPage();
      await open(page, language);
      await drop(page, await middle(page, terminalHalf), [
        photo,
        { name: "photos", refused: "folder" },
        { name: "gone.txt", refused: "unreadable" },
        notes,
        { name: "locked.txt", data: btoa("locked"), fail: true },
      ]);
      // The good files go on beside the refused ones.
      await sent(page, "insert", 2);
      const begins = (await requests(page)).filter(
        (args) => args.action === "begin",
      );
      expect(begins).toHaveLength(1);
      expect(begins[0]?.files).toEqual([
        { name: "photo.png", size: atob(png).length },
        { name: "notes.txt", size: "notes for the agent".length },
      ]);
      await expect(rows(page)).toHaveCount(3);
      for (const [name, notice] of [
        ["photos", words.folder],
        ["gone.txt", words.unreadable],
        ["locked.txt", words.unreadable],
      ] as const)
        await expect(
          rows(page)
            .filter({ hasText: name })
            .getByText(notice, { exact: true }),
        ).toBeVisible();
      // No «Повторить» among the attachments: a file that cannot be read is not tried again.
      await expect(
        page
          .locator(".owner-attachments")
          .getByRole("button", { name: words.retry, exact: true }),
      ).toHaveCount(0);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`${language}-refused-1440.png`),
        animations: "disabled",
      });
      // Only what the window named as a file was asked for.
      expect(
        [
          ...new Set(
            (await calls(page, "window_drop_read")).map((call) => call.index),
          ),
        ].sort(),
      ).toEqual([0, 3, 4]);
      await commands(page, "window_drop_release", 1);
      for (const name of ["photos", "gone.txt", "locked.txt"])
        await rows(page)
          .filter({ hasText: name })
          .getByRole("button", { name: words.cancel, exact: true })
          .click();
      await expect(rows(page)).toHaveCount(0);
      await page.close();
    }
  },
);

test(
  "a tab restarted between the drop and the claim attaches nothing",
  { annotation: bothEngines },
  async ({ page }) => {
    await open(page, "en");
    await drop(page, await middle(page, terminalHalf), [photo], true);
    await commands(page, "window_drop_claim", 1);
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.restart(),
    );
    for (let frame = 0; frame < 2; frame++)
      await page.evaluate(
        () => new Promise((resolve) => requestAnimationFrame(resolve)),
      );
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.releaseClaim(),
    );
    await expect(
      rows(page).getByText(copy.en.restarted, { exact: true }),
    ).toBeVisible();
    await commands(page, "window_drop_release", 1);
    expect(await calls(page, "window_drop_read")).toEqual([]);
    expect(await requests(page)).toEqual([]);
    expect(await typed(page)).toEqual([]);
  },
);

test(
  "a task dragged on the board still moves while the drop watcher is on",
  { annotation: bothEngines },
  async ({ page }) => {
    await open(page, "ru");
    await page.getByRole("tab", { name: "Задачи", exact: true }).click();
    await expect(page.locator(".built-in-board")).toBeVisible();
    const card = page
      .locator("[data-board-card]")
      .filter({ hasText: "Show refunds in the payment history" });
    const toDo = page.locator('[data-column="todo"]');
    await expect(toDo.locator("[data-board-card]")).toHaveCount(1);
    await card.dragTo(toDo.locator("[data-board-card]"));
    await expect(toDo.locator("[data-board-card]")).toHaveCount(2);
    const moves = await page.evaluate(
      () => (window as unknown as WindowProbe).dropProbe.moves,
    );
    expect(moves).toHaveLength(1);
    expect(moves[0]?.board?.status).toBe("todo");
    // The page's own drag is no file drop: the window was asked for nothing.
    await expect(prompt(page)).toHaveCount(0);
    expect(await calls(page, "window_drop_claim")).toEqual([]);
  },
);

const pasteEngines = {
  type: "why-engines",
  description:
    "Chromium and WebKit deliver the keyboard and clipboard events to xterm differently, and both must leave the terminal focused",
};

/** Like terminal-keys.spec.ts, give the browser's paste to the field only if
 * the terminal let the key through. The clipboard belongs to this event. */
async function pastePicture(
  page: Page,
  { mac = false, text = "", mixed = false } = {},
) {
  const field = page.locator(".project-terminals .xterm-helper-textarea");
  await field.focus();
  const left = await field.evaluate(
    (input, { mac, text, mixed, png }) => {
      const key = new KeyboardEvent("keydown", {
        key: "v",
        code: "KeyV",
        ctrlKey: !mac,
        metaKey: mac,
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(key, "keyCode", { value: 86 });
      if (!input.dispatchEvent(key)) return false;
      const clipboardData = new DataTransfer();
      clipboardData.items.add(
        new File(
          [Uint8Array.from(atob(png), (char) => char.charCodeAt(0))],
          "photo.png",
          { type: "image/png" },
        ),
      );
      if (mixed)
        clipboardData.items.add(
          new File(["notes"], "notes.txt", { type: "text/plain" }),
        );
      if (text) clipboardData.setData("text/plain", text);
      input.dispatchEvent(
        new ClipboardEvent("paste", {
          clipboardData,
          bubbles: true,
          cancelable: true,
        }),
      );
      return true;
    },
    { mac, text, mixed, png },
  );
  expect(left).toBe(true);
}

async function expectPicture(page: Page, language: Language) {
  await expect(
    page.locator(".owner-attachments").getByText(copy[language].inserted, {
      exact: true,
    }),
  ).toBeVisible();
  const all = await requests(page);
  expect(all.map((args) => args.action)).toEqual([
    "begin",
    "part",
    "finish",
    "insert",
  ]);
  expect(all[0]).toMatchObject({
    files: [{ name: "photo.png", size: atob(png).length }],
    surface: "terminal",
  });
  expect(all[1]).toMatchObject({ data: png });
  expect(all[3]).not.toHaveProperty("explicit");
  expect(await typed(page)).toEqual([]);
  await expect(
    page.locator(".project-terminals .xterm-helper-textarea"),
  ).toBeFocused();
}

test(
  "a repaired terminal inserts a paperclip picture and a pasted picture on the replacement stream",
  { annotation: pasteEngines },
  async ({ page }) => {
    // A late size makes the view request a fresh snapshot without restarting
    // the agent. Drive the repair clock as in the terminal repair cases.
    await page.clock.install();
    await open(page, "en");
    const screen = page.locator(".project-terminals .terminal-screen");
    await screen.scrollIntoViewIfNeeded();
    await expect(screen.getByText("Codex fixture")).toBeVisible();
    const state = () =>
      page.evaluate(() => {
        const { stream, detached, resizePending } = (
          window as unknown as WindowProbe
        ).dropProbe;
        return { stream, detached, resizePending };
      });
    const first = (await state()).stream;
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.holdResize(),
    );
    await page.setViewportSize({ width: 1360, height: 900 });
    await expect.poll(async () => (await state()).resizePending).toBe(true);
    await page.clock.fastForward(2500);
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.releaseResize(),
    );
    await page.clock.fastForward(600);
    await expect.poll(state).toEqual({
      stream: first + 1,
      detached: [first],
      resizePending: false,
    });
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await expect(screen.getByText("Codex fixture")).toBeVisible();

    const button = page.locator(".terminal-attach-file");
    await expect(button).toBeEnabled();
    const picker = page.waitForEvent("filechooser");
    await button.click();
    await (
      await picker
    ).setFiles({
      name: "picked.png",
      mimeType: "image/png",
      buffer: Buffer.from(png, "base64"),
    });
    const inserted = page
      .locator(".owner-attachments")
      .getByText(copy.en.inserted, { exact: true });
    await expect
      .soft(inserted, "paperclip insertion after repair")
      .toBeVisible();
    // A failed first insertion leaves the panel occupied. Clear it so the
    // same run can also show whether the keyboard reaches the new stream.
    if (await rows(page).count())
      await rows(page)
        .getByRole("button", { name: copy.en.cancel, exact: true })
        .click();
    await expect(button).toBeEnabled();
    await pastePicture(page);
    await expect.soft(inserted, "picture paste after repair").toBeVisible();
    const all = await requests(page);
    expect(all.map(({ action }) => action)).toEqual([
      "begin",
      "part",
      "finish",
      "insert",
      "begin",
      "part",
      "finish",
      "insert",
    ]);
    for (const [index, name] of ["picked.png", "photo.png"].entries()) {
      const [begin, part, finish, insert] = all.slice(index * 4, index * 4 + 4);
      expect(begin).toMatchObject({
        terminal_id: terminals[0]!.id,
        expect_generation: terminals[0]!.generation,
        files: [{ name, size: atob(png).length }],
      });
      expect(part).toMatchObject({ data: png });
      expect(insert).toMatchObject({
        stream: first + 1,
        expect_generation: terminals[0]!.generation,
        index: 0,
      });
      expect(insert).not.toHaveProperty("explicit");
      if (finish?.action !== "finish")
        throw new Error("Missing upload receipt");
      expect(insert).toMatchObject({ upload_id: finish.upload_id });
    }
    expect(await typed(page)).toEqual([]);
    await expect(
      page.locator(".project-terminals .xterm-helper-textarea"),
    ).toBeFocused();
  },
);

async function uploadDuringRepair(
  page: Page,
  source: "paperclip" | "paste",
  layout: "desktop" | "narrow" | "two-tabs" = "desktop",
) {
  await page.clock.install();
  const narrow = layout !== "desktop";
  await open(
    page,
    narrow ? "ru" : "en",
    layout === "two-tabs" ? "two-tabs" : "codex",
  );
  if (layout === "two-tabs") {
    const tab = page.locator(
      `.terminal-tabs [data-terminal="${terminals[0]!.id}"]`,
    );
    await tab.click();
    await expect(tab).toHaveAttribute("aria-selected", "true");
  }
  if (narrow) await page.setViewportSize({ width: 390, height: 844 });
  const screen = page.locator(".project-terminals .terminal-screen");
  await screen.scrollIntoViewIfNeeded();
  await expect(screen.getByText("Codex fixture")).toBeVisible();
  const state = () =>
    page.evaluate(() => {
      const { stream, detached, resizePending } = (
        window as unknown as WindowProbe
      ).dropProbe;
      return { stream, detached, resizePending };
    });
  const { stream: first, detached } = await state();
  await page.evaluate(() =>
    (window as unknown as WindowProbe).dropProbe.holdFinish(),
  );
  const button = page.locator(".terminal-attach-file");
  await expect(button).toBeEnabled();
  if (source === "paperclip") {
    const picker = page.waitForEvent("filechooser");
    await button.click();
    const chooser = await picker;
    await chooser.setFiles({
      name: "picked.png",
      mimeType: "image/png",
      buffer: Buffer.from(png, "base64"),
    });
  } else {
    await pastePicture(page);
  }
  await sent(page, "finish", 1);
  await page.evaluate(() =>
    (window as unknown as WindowProbe).dropProbe.holdResize(),
  );
  await page.setViewportSize(
    narrow ? { width: 400, height: 844 } : { width: 1360, height: 900 },
  );
  await expect.poll(async () => (await state()).resizePending).toBe(true);
  await page.clock.fastForward(2500);
  await page.evaluate(() =>
    (window as unknown as WindowProbe).dropProbe.releaseResize(),
  );
  await page.clock.fastForward(600);
  await expect.poll(state).toEqual({
    stream: first + 1,
    detached: [...detached, first],
    resizePending: false,
  });
  await expect(screen).toHaveAttribute("data-attachment", "attaching");
  await page.evaluate(() =>
    (window as unknown as WindowProbe).dropProbe.releaseFinish(),
  );
  await expect(rows(page)).toHaveCount(1);
  await expect(rows(page).locator("progress")).toHaveCount(0);
  await expect(screen).toHaveAttribute("data-attachment", "attaching");
  expect((await requests(page)).map(({ action }) => action)).toEqual([
    "begin",
    "part",
    "finish",
  ]);
  expect(await typed(page)).toEqual([]);
  return first + 1;
}

async function expectOneInsertion(
  page: Page,
  stream: number,
  explicit: boolean,
) {
  const all = await requests(page);
  expect(all.map(({ action }) => action)).toEqual([
    "begin",
    "part",
    "finish",
    "insert",
  ]);
  const [begin, part, finish, insert] = all;
  expect(begin).toMatchObject({
    terminal_id: terminals[0]!.id,
    expect_generation: terminals[0]!.generation,
  });
  expect(part).toMatchObject({ data: png });
  if (finish?.action !== "finish") throw new Error("Missing upload receipt");
  expect(insert).toMatchObject({
    upload_id: finish.upload_id,
    stream,
    expect_generation: terminals[0]!.generation,
    index: 0,
  });
  if (explicit) expect(insert).toHaveProperty("explicit", true);
  else expect(insert).not.toHaveProperty("explicit");
  expect(await typed(page)).toEqual([]);
  await expect(rows(page)).toHaveCount(0);
}

for (const source of ["paperclip", "paste"] as const) {
  test(
    `a ${source} picture published during repair waits for the replacement snapshot`,
    { annotation: pasteEngines },
    async ({ page }) => {
      const stream = await uploadDuringRepair(page, source);
      await page.evaluate(() =>
        (window as unknown as WindowProbe).dropProbe.releaseSnapshot(),
      );
      await expect(
        page.locator(".project-terminals .terminal-screen"),
      ).toHaveAttribute("data-attachment", "attached");
      await expect(
        page
          .locator(".owner-attachments")
          .getByText(copy.en.inserted, { exact: true }),
      ).toBeVisible();
      await expectOneInsertion(page, stream, false);
    },
  );
}

test(
  "losing the replacement during paste leaves a refusal and only the button inserts",
  { annotation: pasteEngines },
  async ({ page }, info) => {
    const stream = await uploadDuringRepair(page, "paste", "narrow");
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.loseSnapshot(),
    );
    const screen = page.locator(".project-terminals .terminal-screen");
    await expect(screen).toHaveAttribute("data-attachment", "ended");
    await page.locator(".terminal-attach").click();
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await page.setViewportSize({ width: 390, height: 844 });
    expect((await requests(page)).map(({ action }) => action)).toEqual([
      "begin",
      "part",
      "finish",
    ]);
    expect(await typed(page)).toEqual([]);
    const row = rows(page);
    await expect(
      row.getByText("Сейчас в этот терминал нельзя вставить вложение", {
        exact: true,
      }),
    ).toBeVisible();
    const button = row.getByRole("button", {
      name: "Вставить в строку",
      exact: true,
    });
    await expect(button).toBeEnabled();
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath("ru-paste-repair-refusal-390.png"),
      animations: "disabled",
    });
    await button.click();
    await expect(
      page
        .locator(".owner-attachments")
        .getByText(copy.ru.inserted, { exact: true }),
    ).toBeVisible();
    await expectOneInsertion(page, stream + 1, true);
  },
);

test(
  "leaving the tab during the held snapshot inserts nothing and tells the other tab nothing",
  { annotation: pasteEngines },
  async ({ page }) => {
    const stream = await uploadDuringRepair(page, "paste", "two-tabs");
    const tab = page.locator(`.terminal-tabs [data-terminal="${secondId}"]`);
    await tab.click();
    await expect(tab).toHaveAttribute("aria-selected", "true");
    await expect(
      page.locator(".project-terminals .terminal-screen"),
    ).toHaveAttribute("data-attachment", "attached");
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.releaseSnapshot(),
    );
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as WindowProbe).dropProbe.detached,
        ),
      )
      .toContain(stream);
    expect((await requests(page)).map(({ action }) => action)).toEqual([
      "begin",
      "part",
      "finish",
    ]);
    expect(await typed(page)).toEqual([]);
    await expect(rows(page)).toHaveCount(0);
    await expect(page.locator(".owner-attachment-notice")).toHaveCount(0);
    await expect(page.locator(".terminal-attach-file")).toBeDisabled();
  },
);

test(
  "a picture pasted while the stream reattaches waits for the snapshot",
  { annotation: pasteEngines },
  async ({ page }) => {
    await page.clock.install();
    await open(page, "en");
    const screen = page.locator(".project-terminals .terminal-screen");
    await screen.scrollIntoViewIfNeeded();
    await expect(screen.getByText("Codex fixture")).toBeVisible();
    const first = await page.evaluate(() => {
      const probe = (window as unknown as WindowProbe).dropProbe;
      probe.holdResize();
      probe.holdNextSnapshot();
      return probe.stream;
    });
    await page.setViewportSize({ width: 1360, height: 900 });
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as WindowProbe).dropProbe.resizePending,
        ),
      )
      .toBe(true);
    await page.clock.fastForward(2500);
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.releaseResize(),
    );
    await page.clock.fastForward(600);
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as WindowProbe).dropProbe.stream,
        ),
      )
      .toBe(first + 1);
    await expect(screen).toHaveAttribute("data-attachment", "attaching");

    await pastePicture(page);
    await expect.soft(rows(page)).toHaveCount(1);
    await expect(rows(page).locator("progress")).toHaveCount(0);
    await expect(screen).toHaveAttribute("data-attachment", "attaching");
    expect(await typed(page)).toEqual([]);
    expect
      .soft((await requests(page)).map(({ action }) => action))
      .toEqual(["begin", "part", "finish"]);
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.releaseSnapshot(),
    );
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await expect
      .poll(async () => ({
        keys: await typed(page),
        insertions: (await requests(page)).filter(
          ({ action }) => action === "insert",
        ).length,
      }))
      .toEqual({ keys: [], insertions: 1 });
    await expectPicture(page, "en");
    await expectOneInsertion(page, first + 1, false);
  },
);

for (const action of ["accept", "retry"] as const) {
  test(
    `a picture with the stream away at ${action} inserts once when it returns before publication`,
    { annotation: pasteEngines },
    async ({ page }) => {
      await page.clock.install();
      await open(page, "en");
      const screen = page.locator(".project-terminals .terminal-screen");
      await screen.scrollIntoViewIfNeeded();
      await expect(screen.getByText("Codex fixture")).toBeVisible();
      const button = page.locator(".terminal-attach-file");
      await expect(button).toBeEnabled();
      const picker = page.waitForEvent("filechooser");
      await button.click();
      const chooser = await picker;
      const choose = () =>
        chooser.setFiles({
          name: "picked.png",
          mimeType: "image/png",
          buffer: Buffer.from(png, "base64"),
        });
      const panel = page.locator(".owner-attachments");
      const retry = panel.getByRole("button", {
        name: copy.en.retry,
        exact: true,
      });
      if (action === "retry") {
        await page.evaluate(() =>
          (window as unknown as WindowProbe).dropProbe.refuseNextBegin(),
        );
        await choose();
        await expect(retry).toBeEnabled();
        await expect(
          panel.getByText("The files exceed 64 MB in total"),
        ).toBeVisible();
      }

      // Start the replacement before the picker returns or the retry starts.
      const first = await page.evaluate(() => {
        const probe = (window as unknown as WindowProbe).dropProbe;
        probe.holdResize();
        probe.holdNextSnapshot();
        probe.holdFinish();
        return probe.stream;
      });
      await page.setViewportSize({ width: 1360, height: 900 });
      await expect
        .poll(() =>
          page.evaluate(
            () => (window as unknown as WindowProbe).dropProbe.resizePending,
          ),
        )
        .toBe(true);
      await page.clock.fastForward(2500);
      await page.evaluate(() =>
        (window as unknown as WindowProbe).dropProbe.releaseResize(),
      );
      await page.clock.fastForward(600);
      await expect
        .poll(() =>
          page.evaluate(
            () => (window as unknown as WindowProbe).dropProbe.stream,
          ),
        )
        .toBe(first + 1);
      await expect(screen).toHaveAttribute("data-attachment", "attaching");
      if (action === "accept") await expect(button).toBeEnabled();
      else await expect(button).toBeDisabled();
      if (action === "retry") await retry.click();
      else await choose();
      await sent(page, "finish", 1);
      await expect(screen).toHaveAttribute("data-attachment", "attaching");
      await expect(rows(page)).toHaveCount(1);
      await page.evaluate(() =>
        (window as unknown as WindowProbe).dropProbe.releaseSnapshot(),
      );
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      await expect(screen.getByText("Codex fixture")).toBeVisible();
      await page.evaluate(() =>
        (window as unknown as WindowProbe).dropProbe.releaseFinish(),
      );
      await expect(
        panel.getByText(copy.en.inserted, { exact: true }),
      ).toBeVisible();
      await expect(
        panel.getByText("This terminal cannot accept the attachment right now"),
      ).toHaveCount(0);
      const all = await requests(page);
      expect(all.map(({ action }) => action)).toEqual([
        ...(action === "retry" ? ["begin"] : []),
        "begin",
        "part",
        "finish",
        "insert",
      ]);
      const [begin, part, finish, insert] = all.slice(-4);
      expect(begin).toMatchObject({
        terminal_id: terminals[0]!.id,
        expect_generation: terminals[0]!.generation,
        files: [{ name: "picked.png", size: atob(png).length }],
      });
      expect(part).toMatchObject({ data: png });
      if (finish?.action !== "finish")
        throw new Error("Missing upload receipt");
      expect(insert).toMatchObject({
        upload_id: finish.upload_id,
        stream: first + 1,
        expect_generation: terminals[0]!.generation,
        index: 0,
      });
      expect(insert).not.toHaveProperty("explicit");
      expect(await typed(page)).toEqual([]);
      await expect(rows(page)).toHaveCount(0);
    },
  );
}

test(
  "a picture pasted with Ctrl+V in the agent's terminal is attached without Enter",
  { annotation: pasteEngines },
  async ({ page }, info) => {
    await open(page, "ru");
    await expect(page.locator(".terminal-attach-file")).toBeEnabled();
    await pastePicture(page);
    await expectPicture(page, "ru");
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath("ru-paste-1440.png"),
      animations: "disabled",
    });
    // A mixed selection still belongs to the agent. Never take just the picture.
    await pastePicture(page, { mixed: true });
    await expect.poll(() => typed(page)).toEqual(["\x16"]);
    await sent(page, "begin", 1);
  },
);

test(
  "text beside a picture is pasted as text and attaches nothing",
  { annotation: pasteEngines },
  async ({ page }) => {
    await open(page, "en");
    await expect(page.locator(".terminal-attach-file")).toBeEnabled();
    await pastePicture(page, { text: "first\nsecond" });
    await expect
      .poll(() => typed(page))
      .toEqual(["\x1b[200~first\rsecond\x1b[201~"]);
    expect(await requests(page)).toEqual([]);
    await expect(rows(page)).toHaveCount(0);
  },
);

test(
  "a picture pasted while another attachment stands sends nothing",
  { annotation: pasteEngines },
  async ({ page }) => {
    await open(page, "en");
    await drop(page, await middle(page, terminalHalf), [
      { name: "gone.txt", refused: "unreadable" },
    ]);
    await expect(rows(page)).toHaveText(/Could not read the file/);
    await expect(page.locator(".terminal-attach-file")).toBeDisabled();
    await pastePicture(page);
    // The next text paste gives the terminal a chance to send anything queued.
    await pastePicture(page, { text: "draft" });
    await expect.poll(() => typed(page)).toEqual(["\x1b[200~draft\x1b[201~"]);
    expect(await requests(page)).toEqual([]);
    await expect(rows(page)).toHaveCount(1);
    await expect(rows(page)).toContainText("gone.txt");
  },
);

test(
  "a picture pasted in another tab explains the refusal and attaches after the old row is removed",
  {
    annotation: [
      pasteEngines,
      {
        type: "why-languages",
        description: "The refusal has its own wording in both languages",
      },
    ],
  },
  async ({ page, context }, info) => {
    for (const language of ["ru", "en"] as const) {
      const current = language === "ru" ? page : await context.newPage();
      await open(current, language, "two-tabs");
      const words = copy[language];
      const notice = current
        .locator(".owner-attachments")
        .getByText(words.otherTab, { exact: true });
      const selectTab = async (id: string) => {
        const tab = current.locator(`.terminal-tabs [data-terminal="${id}"]`);
        await tab.click();
        await expect(tab).toHaveAttribute("aria-selected", "true");
        await expect(
          current.locator(".project-terminals .terminal-screen"),
        ).toHaveAttribute("data-attachment", "attached");
      };
      const firstId = terminals[0]!.id;
      await selectTab(firstId);
      const screen = ".project-terminals .terminal-screen";
      await current
        .locator(screen)
        .evaluate((element) =>
          element.scrollIntoView({ block: "center", inline: "nearest" }),
        );
      const point = await middle(current, screen);
      await over(current, point);
      try {
        await expect(prompt(current)).toBeVisible();
      } catch (error) {
        const size = await current.evaluate(() => ({
          width: window.innerWidth,
          height: window.innerHeight,
        }));
        console.log("ADE-1206 missing drop prompt", { point, size });
        throw error;
      }
      await drop(current, point, [{ name: "gone.txt", refused: "unreadable" }]);
      await expect(rows(current)).toContainText(words.unreadable);

      await selectTab(secondId);
      await expect(rows(current)).toHaveCount(0);
      await expect(current.locator(".terminal-attach-file")).toBeDisabled();
      await pastePicture(current);
      await expect(notice).toBeVisible();
      expect(await requests(current)).toEqual([]);
      expect(await typed(current)).toEqual([]);
      if (language === "ru") {
        await current.evaluate(() => document.fonts.ready);
        await shot(current, {
          path: info.outputPath("ru-paste-other-tab-390.png"),
          animations: "disabled",
        });
      }

      await selectTab(firstId);
      await expect(notice).toHaveCount(0);
      await expect(rows(current)).toContainText("gone.txt");
      await rows(current).getByRole("button", { name: words.cancel }).click();
      await expect(rows(current)).toHaveCount(0);
      await selectTab(secondId);
      await expect(current.locator(".terminal-attach-file")).toBeEnabled();
      await expect(notice).toHaveCount(0);
      await pastePicture(current);
      await expectPicture(current, language);
      expect((await requests(current))[0]).toMatchObject({
        terminal_id: secondId,
      });
    }
  },
);

test(
  "Cmd+V with a picture on a Mac attaches it",
  { annotation: pasteEngines },
  async ({ page }) => {
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "platform", { value: "MacIntel" });
      Object.defineProperty(navigator, "userAgentData", { value: undefined });
    });
    await open(page, "en", "claude_code");
    await expect(page.locator(".terminal-attach-file")).toBeEnabled();
    await pastePicture(page, { mac: true });
    await expectPicture(page, "en");
  },
);

test(
  "a picture pasted in a paired browser is attached and sends no key to the computer",
  { annotation: pasteEngines },
  async ({ page }, info) => {
    await open(page, "ru", "phone");
    await expect(
      page
        .locator(".terminal-head[data-compact] .terminal-attach-menu")
        .getByRole("button", { name: "Прикрепить", exact: true }),
    ).toBeEnabled();
    await pastePicture(page);
    await expectPicture(page, "ru");
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath("ru-paste-390.png"),
      animations: "disabled",
    });
  },
);

test(
  "a tab restarted after the total refused a drop closes the window's files",
  { annotation: bothEngines },
  async ({ page }) => {
    await open(page, "en");
    const size = 32 * 1024 * 1024;
    await drop(page, await middle(page, terminalHalf), [
      { name: "one.bin", size },
      { name: "two.bin", size },
      { name: "three.bin", size: 1 },
    ]);
    await expect(
      rows(page).getByText("The files exceed 64 MB in total", { exact: true }),
    ).toHaveCount(3);
    await commands(page, "window_drop_claim", 1);
    expect(await calls(page, "window_drop_release")).toEqual([]);
    await page.evaluate(() =>
      (window as unknown as WindowProbe).dropProbe.restart(),
    );
    await expect(
      rows(page).getByText(copy.en.restarted, { exact: true }),
    ).toHaveCount(3);
    await commands(page, "window_drop_release", 1);
    expect(await calls(page, "window_drop_read")).toEqual([]);
    expect(await requests(page)).toEqual([]);
    expect(await typed(page)).toEqual([]);
  },
);
