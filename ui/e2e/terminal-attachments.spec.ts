import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Args } from "../src/ipc/wire";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  epoch,
  leadRole,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";

type Put = Args<"attachment.put">;
type Outcome = "accept" | "disconnect" | "draft-changed" | "text-only";
type UploadProbe = {
  publishUpdates(holdAccounts: boolean): void;
  startTurn(): void;
  accountReads(): { requested: number; held: number };
  releaseAccounts(): void;
  release(outcome: Outcome): void;
  requests: Put[];
  keys: string[];
};
type WindowProbe = Window & { attachmentProbe: UploadProbe };
type Setup = FixtureBuild & {
  project: typeof teamProject;
  terminal: (typeof terminals)[number];
  roles: typeof roles;
  epoch: string;
  screenLabel?: string;
  attachments?: boolean;
  others?: (typeof terminals)[number][];
};

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let stream = 0;
  let ev = 1;
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const terminal = setup.terminal;
  const tabs = [terminal, ...(setup.others ?? [])];
  const screen = enc.encode(
    `\x1b[?2004h${setup.screenLabel ?? "Codex fixture"}\r\n`,
  );
  let holdAccounts = false;
  let accountRequests = 0;
  const pendingAccounts: number[] = [];
  const requests: Put[] = [];
  const keys: string[] = [];
  let release: (outcome: Outcome) => void = () => {};
  let outcome: Outcome = "accept";
  let uploads = 0;
  let files: { name: string; size: number }[] = [];
  const fileId = "01a254bc-f780-7000-8000-5eed00000011";
  const send = (frame: object) => {
    const bytes = enc.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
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
    started_at: terminal.created_at,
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
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: null },
    git: { available: true, version: null },
    projects_root: "/projects",
  };

  async function attachment(id: number, args: Put) {
    requests.push(args);
    switch (args.action) {
      case "begin": {
        files = args.files;
        outcome = "accept";
        const suffix = (100 + ++uploads).toString().padStart(12, "0");
        return reply(id, { upload_id: `01a254bc-f780-7000-8000-${suffix}` });
      }
      case "part":
        if (args.offset === 0)
          outcome = await new Promise<Outcome>((resolve) => {
            release = resolve;
          });
        if (outcome === "disconnect") {
          const bytes = enc.encode(
            JSON.stringify({ reason: "fixture_disconnect" }),
          );
          const end = new Uint8Array(bytes.length + 1);
          end[0] = 0xff;
          end.set(bytes, 1);
          channel?.({ index: index++, message: end });
          return;
        }
        return reply(id, { next_offset: args.offset + atob(args.data).length });
      case "finish": {
        const file = files[args.index];
        if (!file) return refuse(id, "attachment_expired");
        return reply(id, {
          ...file,
          file_id: fileId,
          media_type: "image/png",
          path: `/projects/payments/.adehq/attachments/attachment-${fileId}.png`,
        });
      }
      case "insert":
        if (outcome === "draft-changed" && !args.explicit)
          return refuse(id, "attachment_draft");
        if (outcome === "text-only" && !args.path_only)
          return refuse(id, "attachment_image_unsupported");
        return reply(id, { written: 98 });
      case "cancel":
        return reply(id, {});
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_RENDERER: "dom",
    attachmentProbe: {
      publishUpdates(hold: boolean) {
        const role = setup.roles.find(
          (role) => role.terminal_id === terminal.id,
        );
        if (!role) throw new Error("Missing fixture role for the terminal");
        holdAccounts = hold;
        accountRequests = 0;
        const updated_at = new Date(
          Date.parse(role.updated_at) + 1000,
        ).toISOString();
        publish("role.updated", { role: { ...role, updated_at } });
        publish("terminal.updated", {
          terminal: { ...terminal, title_program: "Codex fixture" },
        });
      },
      startTurn() {
        if (!terminal.agent) throw new Error("Missing fixture agent");
        publish("terminal.updated", {
          terminal: {
            ...terminal,
            agent: { ...terminal.agent, state: "running" },
          },
        });
      },
      accountReads: () => ({
        requested: accountRequests,
        held: pendingAccounts.length,
      }),
      releaseAccounts() {
        holdAccounts = false;
        for (const id of pendingAccounts.splice(0)) reply(id, { accounts: [] });
      },
      release: (value: Outcome) => release(value),
      requests,
      keys,
    },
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
        if (command === "desktop_build") return setup.desktop;
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          index = 0;
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          dec.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          id: number;
          op: string;
          args: unknown;
        };
        const { t, id, op } = frame;
        if (t === "hello")
          return send({
            t: "welcome",
            protocol: 1,
            core,
            limits,
            features: [
              "agents",
              "accounts",
              ...(setup.attachments === false ? [] : ["attachments"]),
            ],
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        if (t !== "req") return null;
        switch (op) {
          case "core.status":
            return reply(id, status);
          case "events.subscribe":
            return reply(id, {
              sub: 1,
              cursor: { epoch: setup.epoch, ev },
              snapshot: {
                core: status,
                projects: [setup.project],
                terminals: tabs,
                operations: [],
                worktrees: [],
                accounts: [],
              },
            });
          case "terminal.list":
            return reply(id, { terminals: tabs });
          case "role.list":
            return reply(id, { roles: setup.roles });
          case "worktree.list":
            return reply(id, { worktrees: [] });
          case "account.list":
            if ((frame.args as Args<"account.list">).client === "codex") {
              accountRequests++;
              if (holdAccounts) {
                pendingAccounts.push(id);
                return null;
              }
            }
            return reply(id, { accounts: [] });
          case "terminal.attach": {
            ++stream;
            reply(id, {
              stream,
              mode: "control",
              mode_used: "snapshot",
              generation: terminal.generation,
              state: terminal.state,
              size: terminal.size,
              output_epoch: setup.epoch,
              seq_head: screen.length,
            });
            send({
              t: "evt",
              stream,
              name: "stream.snapshot",
              data: {
                snap: 1,
                seq: screen.length,
                generation: terminal.generation,
                ...terminal.size,
                encoding: "vt-replay-1",
                bytes: screen.length,
              },
            });
            const message = new Uint8Array(17 + screen.length);
            message[0] = 1;
            const header = new DataView(message.buffer, 1);
            header.setUint8(0, 2);
            header.setUint8(1, 1);
            header.setUint32(4, stream);
            header.setBigUint64(8, BigInt(screen.length));
            message.set(screen, 17);
            channel?.({ index: index++, message });
            return null;
          }
          case "terminal.input": {
            const bytes = atob((frame.args as { data: string }).data);
            keys.push(bytes);
            return reply(id, { written: bytes.length });
          }
          case "terminal.resize":
            return reply(id, { size: terminal.size });
          case "terminal.detach":
            return reply(id, {});
          case "attachment.put":
            // The bridge acknowledges transport before the core settles the request.
            void attachment(id, frame.args as Put);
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
    attach: "Attach file",
    close: "Close",
    progress: "Attachment upload",
    retry: "Try again",
    disconnected: "Connection lost",
    refused: "This model cannot see images",
    insertPath: "Insert file path",
    inserted:
      "Attachment added to the input line. Send your message to the agent",
    cancel: "Remove attachment",
  },
  ru: {
    attach: "Прикрепить файл",
    close: "Закрыть",
    progress: "Загрузка файла",
    retry: "Повторить",
    disconnected: "Связь прервалась",
    refused: "Эта модель не видит картинки",
    insertPath: "Вставить путь к файлу",
    inserted: "Вложение добавлено в строку ввода. Отправьте сообщение агенту",
    cancel: "Убрать вложение",
  },
} as const;
const widths = [390, 1024, 1200, 1440] as const;
const file = {
  name: "Фото 'draft'\n.png",
  mimeType: "image/png",
  buffer: Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAAEklEQVR4nGN4LuMvfzTCyPMqABMiA98JNQ7jAAAAAElFTkSuQmCC",
    "base64",
  ),
};

async function open(
  page: Page,
  language: "en" | "ru",
  mode: "codex" | "claude_code" | "shell" | "managed" = "codex",
  attachments = true,
  others: (typeof terminals)[number][] = [],
) {
  const base = terminals[0]!;
  const client = mode === "codex" ? "codex" : "claude_code";
  const shell = mode === "shell";
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  await addCoreBridge(page, bridge, {
    project: teamProject,
    epoch,
    attachments,
    others,
    terminal: {
      ...base,
      state: "running",
      ...(shell
        ? { shell: { program: "/bin/bash", args: [] }, accounts: [] }
        : {}),
      ...(mode === "claude_code"
        ? { title: "Claude Code", title_user: "Claude Code" }
        : {}),
      agent: shell
        ? undefined
        : {
            ...base.agent!,
            client,
            state: "waiting_input",
            session: { ...base.agent!.session, client },
            notes:
              mode === "managed" ? ["managed_dialogue"] : base.agent!.notes,
          },
    },
    roles: shell
      ? roles.filter((role) => role.terminal_id !== base.id)
      : roles.map((role) => {
          const other = others.find((tab) => tab.agent?.role_id === role.id);
          if (other) return { ...role, client, terminal_id: other.id };
          return role.terminal_id === base.id ? { ...role, client } : role;
        }),
    screenLabel: shell
      ? "$ "
      : mode === "claude_code"
        ? "Claude Code"
        : undefined,
  });
  await page.goto(`/?project=${teamProject.id}&tab=terminals`);
  if (mode === "managed") {
    await expect(
      page.locator(".role-view-dialogue .managed-composer"),
    ).toBeVisible();
    return;
  }
  await expect(
    page.locator(".project-terminals .terminal-screen"),
  ).toHaveAttribute("data-attachment", "attached");
}

const history = (page: Page) =>
  page.evaluate(
    () => (window as unknown as WindowProbe).attachmentProbe.requests,
  );
const releaseCore = (page: Page, outcome: Outcome) =>
  page.evaluate(
    (value) =>
      (window as unknown as WindowProbe).attachmentProbe.release(value),
    outcome,
  );
const count = (page: Page, action: Put["action"], times: number) =>
  expect
    .poll(
      async () =>
        (await history(page)).filter((args) => args.action === action).length,
    )
    .toBe(times);

const accountReads = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as WindowProbe).attachmentProbe.accountReads(),
  );
const releaseAccounts = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as WindowProbe).attachmentProbe.releaseAccounts(),
  );

async function chooseDuringAccountRefresh(page: Page, hold: boolean) {
  const attach = page.getByRole("button", {
    name: copy.en.attach,
    exact: true,
  });
  const picker = page.waitForEvent("filechooser");
  await attach.click();
  const choice = await picker;
  await page.evaluate(
    (hold) =>
      (window as unknown as WindowProbe).attachmentProbe.publishUpdates(hold),
    hold,
  );
  await expect
    .poll(
      async () => {
        const reads = await accountReads(page);
        return hold ? reads.held : reads.requested;
      },
      { message: "The terminal update prompts a Codex account.list read" },
    )
    .toBeGreaterThan(0);
  return choice;
}

async function frames(
  page: Page,
  info: TestInfo,
  language: keyof typeof copy,
  state: string,
  sizes: readonly number[] = widths,
) {
  for (const width of sizes) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.evaluate(() => document.fonts.ready);
    const row =
      state === "button"
        ? page.getByRole("button", { name: copy[language].attach, exact: true })
        : page.locator(".owner-attachments");
    await expect(row).toBeVisible();
    expect(
      await row.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    ).toBe(true);
    if (state === "retry" && width === 390) {
      const remove = row.getByRole("button", {
        name: copy[language].cancel,
        exact: true,
      });
      const size = await remove.evaluate((button) => {
        const { width, height } = button.getBoundingClientRect();
        return { width, height };
      });
      console.log(
        `ADE-1206 ${language} remove at 390: ${size.width} x ${size.height}`,
      );
      expect(size.width).toBeGreaterThanOrEqual(44);
      expect(size.height).toBeGreaterThanOrEqual(44);
    }
    await shot(page, {
      path: info.outputPath(`${language}-${state}-${width}.png`),
      animations: "disabled",
    });
  }
}

for (const language of ["en", "ru"] as const) {
  test(`attachments in the window in ${language} @webkit`, async ({
    page,
  }, info) => {
    const words = copy[language];
    await open(page, language);
    const attach = page.getByRole("button", {
      name: words.attach,
      exact: true,
    });
    await expect(attach).toBeEnabled();
    await frames(page, info, language, "button");
    const picker = page.waitForEvent("filechooser");
    await attach.click();
    await (await picker).setFiles(file);
    await count(page, "part", 1);
    await expect(
      page.getByRole("progressbar", { name: words.progress }),
    ).toBeVisible();
    await frames(page, info, language, "progress");
    await count(page, "insert", 0);
    await releaseCore(page, "disconnect");
    await expect(
      page.getByText(words.disconnected, { exact: true }),
    ).toBeVisible();
    await frames(page, info, language, "disconnected");
    const attachments = page.locator(".owner-attachments");
    const retry = attachments.getByRole("button", {
      name: words.retry,
      exact: true,
    });
    await expect(retry).toBeEnabled();
    await frames(page, info, language, "retry", [390, 1440]);
    await retry.click();
    await count(page, "part", 2);
    await releaseCore(page, "draft-changed");
    await expect(
      attachments.getByRole("button", {
        name: language === "ru" ? "Вставить в строку" : "Insert in the draft",
      }),
    ).toBeEnabled();
    await attachments
      .getByRole("button", {
        name: language === "ru" ? "Вставить в строку" : "Insert in the draft",
      })
      .click();
    await expect(
      attachments.getByText(words.inserted, { exact: true }),
    ).toBeVisible();
    await expect(
      attachments.getByRole("button", { name: words.cancel }),
    ).toHaveCount(0);
    await frames(page, info, language, "inserted");
    const requests = await history(page);
    const begins = requests.filter((args) => args.action === "begin");
    expect(begins).toHaveLength(2);
    expect(begins[1]?.files).toEqual(begins[0]?.files);
    expect(begins[0]?.files[0]?.name).toBe("Фото 'draft'_.png");
    const inserts = requests.filter((args) => args.action === "insert");
    expect(inserts).toHaveLength(2);
    expect(inserts[0]?.explicit).toBeUndefined();
    expect(inserts[1]?.explicit).toBe(true);
    expect(
      await page.evaluate(
        () => (window as unknown as WindowProbe).attachmentProbe.keys,
      ),
    ).toEqual([]);

    const another = page.waitForEvent("filechooser");
    await attach.click();
    await (await another).setFiles(file);
    await count(page, "part", 3);
    await releaseCore(page, "text-only");
    await expect(
      attachments.getByText(words.refused, { exact: true }),
    ).toBeVisible();
    await frames(page, info, language, "refusal");
    await expect(
      attachments.getByRole("button", { name: words.insertPath }),
    ).toBeVisible();
    await attachments.getByRole("button", { name: words.cancel }).click();
    await expect(
      attachments.getByText(words.refused, { exact: true }),
    ).toHaveCount(0);
    await expect
      .poll(
        async () =>
          (await history(page)).filter(
            (args) => args.action === "cancel" && args.index === 0,
          ).length,
      )
      .toBe(1);
    await count(page, "insert", 3);
  });
}

test("two chosen files share one begin and an oversized neighbour stays out @chromium", async ({
  page,
}) => {
  const first = {
    name: "first.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("one"),
  };
  const second = {
    name: "second.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("two"),
  };
  await open(page, "en");
  const attach = page.getByRole("button", {
    name: copy.en.attach,
    exact: true,
  });
  const picker = page.waitForEvent("filechooser");
  await attach.click();
  await (await picker).setFiles([first, second]);
  for (let n = 1; n <= 2; n++) {
    await count(page, "part", n);
    await releaseCore(page, "accept");
  }
  await count(page, "insert", 2);
  await expect(attach).toBeEnabled();
  const next = page.waitForEvent("filechooser");
  await attach.click();
  const input = (await next).element();
  await input.evaluate((element) => {
    if (!(element instanceof HTMLInputElement))
      throw new Error("Missing file input");
    const files = new DataTransfer();
    files.items.add(new File(["ok"], "good.txt", { type: "text/plain" }));
    files.items.add(
      new File([new Uint8Array(32 * 1024 * 1024 + 1)], "large.txt", {
        type: "text/plain",
      }),
    );
    element.files = files.files;
    element.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await count(page, "part", 3);
  await expect(
    page.getByText("The file exceeds 32 MB", { exact: true }),
  ).toBeVisible();
  await releaseCore(page, "accept");
  await count(page, "insert", 3);
  const requests = await history(page);
  expect(
    requests
      .filter((args) => args.action === "begin")
      .map((args) => args.files),
  ).toEqual([
    [
      { name: first.name, size: 3 },
      { name: second.name, size: 3 },
    ],
    [{ name: "good.txt", size: 2 }],
  ]);
  expect(
    requests.filter((args) => args.action === "part").map((args) => args.index),
  ).toEqual([0, 1, 0]);
});

for (const hold of [false, true]) {
  test(`a photo is added with account.list ${hold ? "held" : "answered immediately"}`, async ({
    page,
  }) => {
    await open(page, "en");
    try {
      const choice = await chooseDuringAccountRefresh(page, hold);
      await choice.setFiles(file);
      await count(page, "begin", 1);
      await count(page, "part", 1);
      await releaseCore(page, "accept");
      const inserted = page.getByText(copy.en.inserted, { exact: true });
      await expect(inserted).toBeVisible();
      expect(
        (await history(page)).filter(({ action }) => action === "begin"),
      ).toHaveLength(1);
      if (hold) {
        expect((await accountReads(page)).held).toBeGreaterThan(0);
        const row = page.locator(".owner-attachments .owner-attachment-row");
        await expect(row).toHaveCount(0);
        await releaseAccounts(page);
        await expect.poll(async () => (await accountReads(page)).held).toBe(0);
        await expect(inserted).toBeVisible();
        await expect(row).toHaveCount(0);
      }
    } finally {
      await releaseAccounts(page);
    }
  });
}

test("an oversized photo shows its size notice with account.list held", async ({
  page,
}) => {
  await open(page, "en");
  try {
    const choice = await chooseDuringAccountRefresh(page, true);
    await choice.element().evaluate((element, png) => {
      if (!(element instanceof HTMLInputElement))
        throw new Error("Missing file input");
      const bytes = new Uint8Array(10 * 1024 * 1024 + 1);
      bytes.set(Uint8Array.from(atob(png), (byte) => byte.charCodeAt(0)));
      const files = new DataTransfer();
      files.items.add(new File([bytes], "large.png", { type: "image/png" }));
      element.files = files.files;
      element.dispatchEvent(new Event("change", { bubbles: true }));
    }, file.buffer.toString("base64"));
    await expect(
      page.getByText("The photo exceeds 10 MB", { exact: true }),
    ).toBeVisible();
    expect(
      (await history(page)).filter(({ action }) => action === "begin"),
    ).toHaveLength(0);
    expect((await accountReads(page)).held).toBeGreaterThan(0);
  } finally {
    await releaseAccounts(page);
  }
});

test("Claude Code terminal inserts a photo into the draft @webkit", async ({
  context,
}, info) => {
  for (const [language, width, height] of [
    ["ru", 390, 844],
    ["en", 1440, 900],
  ] as const) {
    const page = await context.newPage();
    await page.setViewportSize({ width, height });
    await open(page, language, "claude_code");
    const attachments = page.locator(".owner-attachments");
    const words = copy[language];
    const attach = page.getByRole("button", {
      name: words.attach,
      exact: true,
    });
    await expect(attach).toBeEnabled();
    const picker = page.waitForEvent("filechooser");
    await attach.click();
    await (await picker).setFiles(file);
    await count(page, "part", 1);
    await releaseCore(page, "accept");
    await expect(attachments.getByRole("status")).toHaveText(words.inserted);
    await frames(page, info, language, "inserted", [width]);
    const requests = await history(page);
    expect(requests.map(({ action }) => action)).toEqual([
      "begin",
      "part",
      "finish",
      "insert",
    ]);
    expect(requests.at(-1)).not.toHaveProperty("path_only");
    expect(requests.at(-1)).not.toHaveProperty("explicit");
    expect(
      await page.evaluate(
        () => (window as unknown as WindowProbe).attachmentProbe.keys,
      ),
    ).toEqual([]);
    await page.close();
  }

  for (const mode of ["shell", "managed"] as const) {
    await test.step(`Attach is absent in ${mode}`, async () => {
      const page = await context.newPage();
      await open(page, "en", mode);
      await expect(
        page.locator(".terminal-head, .owner-attachments").getByRole("button", {
          name: copy.en.attach,
          exact: true,
          includeHidden: true,
        }),
      ).toHaveCount(0);
      await page.close();
    });
  }
});

const handTab = {
  ...terminals[0]!,
  id: "01a254bc-f780-7002-8002-5eed00000021",
  title: "Claude Code",
  title_user: "Claude Code",
  position: 1,
  shell: { program: "/bin/bash", args: [] },
  accounts: [],
  agent: undefined,
  hand_session: { client: "claude_code" as const },
};
const leadTab = {
  ...terminals[0]!,
  id: "01a254bc-f780-7002-8002-5eed00000022",
  title: "Lead",
  title_user: "Lead",
  position: 2,
  agent: {
    ...terminals[0]!.agent!,
    role_id: leadRole,
    client: "claude_code" as const,
    state: "waiting_input" as const,
  },
};
const shellTabs = [3, 4].map((position) => ({
  ...terminals[0]!,
  id: `01a254bc-f780-7002-8002-5eed0000002${position}`,
  position,
  shell: { program: "/bin/bash", args: [] },
  accounts: [],
  agent: undefined,
}));
const tabOf = (page: Page, id: string) =>
  page.locator(`.project-terminals [role="tab"][data-terminal="${id}"]`);

/** The header's buttons that reach past the card; the tabs scroll in their strip. */
const outsideHeader = (page: Page) =>
  page.locator(".project-terminals .terminal-head").evaluate((card) => {
    const edge = card.getBoundingClientRect();
    const past = (box: DOMRect) =>
      box.left < edge.left - 0.5 ||
      box.right > edge.right + 0.5 ||
      box.top < edge.top - 0.5 ||
      box.bottom > edge.bottom + 0.5;
    const place = (box: DOMRect) =>
      `${Math.round(box.left)}-${Math.round(box.right)} of ${Math.round(edge.left)}-${Math.round(edge.right)}`;
    const outside: string[] = [];
    for (const button of card.querySelectorAll("button")) {
      if (button.closest(".terminal-tabs") || !button.checkVisibility())
        continue;
      const box = button.getBoundingClientRect();
      if (box.width > 0 && box.height > 0 && past(box))
        outside.push(
          `${button.getAttribute("aria-label") ?? button.textContent.trim()}: ${place(box)}`,
        );
    }
    const strip = card.querySelector(".terminal-tabs")?.getBoundingClientRect();
    if (strip && past(strip)) outside.push(`tab strip: ${place(strip)}`);
    return outside;
  });

for (const language of ["en", "ru"] as const) {
  test(`an idle Claude Code tab keeps its terminal height when Attach is offered in ${language}`, async ({
    context,
  }, info) => {
    const heights: Record<"plain" | "offered", Record<string, number>> = {
      plain: {},
      offered: {},
    };
    const outside: Record<string, string[]> = {};
    for (const [width, height] of [
      [800, 600],
      [1440, 900],
    ] as const) {
      for (const state of ["plain", "offered", "five tabs"] as const) {
        if (state === "five tabs" && width !== 800) continue;
        const page = await context.newPage();
        await page.setViewportSize({ width, height });
        await open(
          page,
          language,
          "claude_code",
          state !== "plain",
          state === "five tabs" ? [handTab, leadTab, ...shellTabs] : [],
        );
        if (state === "five tabs") {
          await tabOf(page, terminals[0]!.id).click();
          await expect(tabOf(page, terminals[0]!.id)).toHaveAttribute(
            "aria-selected",
            "true",
          );
          await expect(
            page.locator(".project-terminals .terminal-screen"),
          ).toHaveAttribute("data-attachment", "attached");
        }
        const attach = page.getByRole("button", {
          name: copy[language].attach,
          exact: true,
        });
        if (state === "plain") await expect(attach).toHaveCount(0);
        else await expect(attach).toBeEnabled();
        await page.evaluate(() => document.fonts.ready);
        const key = `${language} ${width}x${height}`;
        if (state === "five tabs") {
          await expect(page.locator(".terminal-attach-file")).toHaveCount(1);
        } else {
          const box = await page
            .locator(".project-terminals .terminal-screen")
            .boundingBox();
          if (!box) throw new Error("Missing terminal box");
          heights[state][key] = box.height;
        }
        const past = await outsideHeader(page);
        if (past.length) outside[`${key} ${state}`] = past;
        if (state !== "plain")
          await shot(page, {
            path: info.outputPath(
              `${language}-idle-${width}${state === "five tabs" ? "-five" : ""}.png`,
            ),
            animations: "disabled",
          });
        await page.close();
      }
    }
    console.log(`ADE-1206 terminal heights: ${JSON.stringify(heights)}`);
    console.log(
      `ADE-1206 header buttons past the card: ${JSON.stringify(outside)}`,
    );
    expect.soft(outside).toEqual({});
    expect(heights.offered).toEqual(heights.plain);
  });
}

test("the inserted line leaves on Close and on the agent's next turn, and the terminal regains its height", async ({
  page,
}) => {
  const base = terminals[0]!;
  const byHand = handTab;
  const lead = leadTab;
  const tab = (id: string) => tabOf(page, id);
  await page.setViewportSize({ width: 800, height: 600 });
  await open(page, "en", "claude_code", true, [byHand, lead]);
  await tab(base.id).click();
  await expect(tab(base.id)).toHaveAttribute("aria-selected", "true");
  await page.evaluate(() => document.fonts.ready);
  const screen = page.locator(".project-terminals .terminal-screen");
  const height = async () => (await screen.boundingBox())?.height;
  const attachments = page.locator(".owner-attachments");
  const inserted = attachments.getByText(copy.en.inserted, { exact: true });
  const attach = page.getByRole("button", {
    name: copy.en.attach,
    exact: true,
  });
  const idle = await height();
  expect(idle).toBeGreaterThan(0);
  for (const [parts, leave] of [
    [
      1,
      () =>
        attachments
          .getByRole("button", { name: copy.en.close, exact: true })
          .click(),
    ],
    [
      2,
      () =>
        page.evaluate(() =>
          (window as unknown as WindowProbe).attachmentProbe.startTurn(),
        ),
    ],
  ] as const) {
    await expect(attach).toBeEnabled();
    const picker = page.waitForEvent("filechooser");
    await attach.click();
    await (await picker).setFiles(file);
    await count(page, "part", parts);
    await releaseCore(page, "accept");
    await expect(inserted).toBeVisible();
    expect(await height()).toBeLessThan(idle!);
    await leave();
    await expect(attachments).toHaveCount(0);
    await expect.poll(height).toBe(idle);
  }
  // An agent's tab, a hand-started Claude Code, another agent's tab: each
  // has one paperclip, and it opens the picker.
  for (const id of [base.id, byHand.id, lead.id]) {
    await tab(id).click();
    await expect(tab(id)).toHaveAttribute("aria-selected", "true");
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await expect(attach).toBeEnabled();
    await expect(page.locator(".terminal-attach-file")).toHaveCount(1);
    const picker = page.waitForEvent("filechooser");
    await attach.click();
    await picker;
    await expect(page.locator(".terminal-attach-file")).toHaveCount(1);
  }
  expect(
    await page.evaluate(
      () => (window as unknown as WindowProbe).attachmentProbe.keys,
    ),
  ).toEqual([]);
});
