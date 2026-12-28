// ADE-749: «Проверить вход» while Claude Code gives no new answer. The core then keeps the stored
// sign-in with its time (accounts.md 1.5), and by that time the page tells the person so. The core
// is a bridge in the page: no real core, client or account.
import {
  expect,
  test,
  type Page,
  type Route,
  type TestInfo,
} from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_ExitStatus,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const epoch = "01a254bc-f780-7000-8000-749000000000";
const before = "2026-12-25T02:00:00.000Z";
const path = "/home/user/.claude";

const account: Common_Account = {
  id: "01a254bc-f780-7004-8004-749000000001",
  client: "claude_code",
  label: "Claude рабочий",
  kind: "subscription",
  overage: "none",
  home: {
    path,
    canonical_path: path,
    location: "client_default",
    origin: "adopted",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: null,
    identity: null,
    plan: null,
    expires_at: null,
    checked_at: before,
  },
  limits: null,
  projection: "none",
  created_at: before,
  updated_at: before,
};

const labels = {
  ru: {
    more: "Действия: Claude рабочий",
    check: "Проверить вход",
    chip: "Вход выполнен",
    line: "Claude Code пока не дал нового ответа. Проверьте ещё раз через минуту.",
  },
  en: {
    more: "Actions: Claude рабочий",
    check: "Check sign-in",
    chip: "Signed in",
    line: "Claude Code has not given a new answer yet. Check again in a minute.",
  },
} as const;

interface Bridge {
  checks: number;
  detections: number;
  installed: boolean;
  /** The time of Claude Code's new answer; without one the core keeps the stored sign-in. */
  answered: string | undefined;
  register(): void;
  finishSignIn(status: Common_ExitStatus): void;
  reportSignIn(signIn: Partial<Common_Account["sign_in"]>): void;
  refuseHome(): void;
  reportVersion(version: string): void;
}

type Setup = FixtureBuild & {
  account: Common_Account;
  epoch: string;
  acceptTerminalResize?: boolean;
  beforeRegistration?: boolean;
};

/** How often the page asked the core for a check. */
const checksOf = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.checks,
  );

function coreBridge(setup: Setup) {
  const { account } = setup;
  const at = account.created_at;
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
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
    store: {
      state: "ok",
      schema_version: 18,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Map<number, string[]>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  function emit(topic: "accounts" | "terminals", name: string, data: object) {
    ev += 1;
    for (const [sub, topics] of subscriptions)
      if (topics.includes(topic)) send({ t: "evt", sub, ev, name, data });
  }
  let tab: Common_Terminal | undefined;
  let signInCount = 0;
  let registered = !setup.beforeRegistration;
  const bridge: Bridge = {
    checks: 0,
    detections: 0,
    installed: true,
    answered: undefined,
    register() {
      registered = true;
      emit("accounts", "account.added", { account });
    },
    finishSignIn(status) {
      if (!tab) throw new Error("No sign-in tab");
      const exit = {
        status,
        reason: "exited" as const,
        forced: false,
        at: "2026-12-25T02:00:10.000Z",
      };
      tab = { ...tab, state: "exited", exit };
      emit("terminals", "terminal.updated", { terminal: tab });
      emit("terminals", "terminal.exited", {
        terminal_id: tab.id,
        generation: tab.generation,
        exit,
        final_seq: 0,
      });
    },
    reportSignIn(signIn) {
      account.sign_in = {
        ...account.sign_in,
        ...signIn,
        checked_at: "2026-12-25T02:00:11.000Z",
      };
      emit("accounts", "account.updated", { account });
    },
    refuseHome() {
      account.home = { ...account.home, state: "missing" };
      emit("accounts", "account.updated", { account });
    },
    reportVersion(version) {
      emit("accounts", "account.client_version.updated", {
        client: account.client,
        program: "/usr/local/bin/claude",
        version,
      });
    },
  };
  const check = () => {
    bridge.checks += 1;
    if (bridge.answered) {
      account.sign_in.checked_at = bridge.answered;
      ev += 1;
      for (const [sub, topics] of subscriptions)
        if (topics.includes("accounts"))
          send({
            t: "evt",
            sub,
            ev,
            name: "account.updated",
            data: { account },
          });
    }
    return { account };
  };
  const answer = (
    op: string,
    args: { topics?: string[]; cols?: number; rows?: number },
  ): object | undefined => {
    switch (op) {
      case "core.status":
        return { ...status, limits };
      case "events.subscribe": {
        const sub = subscriptions.size + 1;
        subscriptions.set(sub, args.topics ?? []);
        return {
          sub,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: [],
            terminals: [],
            operations: [],
            worktrees: [],
            accounts: registered ? [account] : [],
          },
        };
      }
      case "account.list":
        return { accounts: registered ? [account] : [] };
      case "terminal.list":
        return { terminals: tab ? [tab] : [] };
      case "account.sign_in": {
        tab = {
          id: `01a254bc-f780-7007-8007-74900000000${++signInCount}`,
          project_id: null,
          worktree_id: null,
          cwd: account.home.path,
          shell: { program: "/fixture/sign-in", args: [] },
          title: "Fixture sign-in",
          title_user: null,
          title_program: null,
          size: { cols: 40, rows: 12 },
          state: "running",
          generation: 1,
          process: null,
          exit: null,
          survivors: "none",
          output_epoch: setup.epoch,
          seq_head: 0,
          attached: 0,
          position: 0,
          created_at: at,
        };
        emit("terminals", "terminal.added", { terminal: tab });
        return { terminal_id: tab.id };
      }
      case "terminal.attach":
        return {
          stream: 1,
          mode: "control",
          mode_used: "snapshot",
          output_epoch: setup.epoch,
          size: { cols: 40, rows: 12 },
          state: tab?.state ?? "running",
          generation: 1,
          seq_head: 0,
          size_owner: false,
        };
      case "terminal.resize":
        if (setup.acceptTerminalResize && args.cols && args.rows)
          return { size: { cols: args.cols, rows: args.rows } };
        return undefined;
      case "terminal.detach":
        return { stream: 1 };
      case "terminal.close":
        if (tab) emit("terminals", "terminal.removed", { terminal_id: tab.id });
        tab = undefined;
        return {};
      case "account.detect":
        bridge.detections += 1;
        return {
          clients: [
            {
              client: account.client,
              installed: bridge.installed,
              program: bridge.installed ? "/usr/local/bin/claude" : null,
              version: null,
              home_variable: null,
              default_home: account.home.path,
              multi_account: true,
              checked_at: at,
            },
          ],
          candidates: [],
        };
      case "account.client_icons":
        return { icons: [] };
      case "account.read_limits":
        if (setup.beforeRegistration)
          return { account_id: account.id, reading: null };
        return undefined;
      case "account.check_sign_in":
        return check();
    }
  };
  Object.assign(window, {
    isTauri: true,
    ADE_BRIDGE: bridge,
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
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as { t: string; id: number; op: string; args: object };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            const result = answer(frame.op, frame.args);
            send({
              t: "res",
              id: frame.id,
              ev,
              ...(result
                ? { ok: true, result }
                : {
                    ok: false,
                    error: {
                      code: "unsupported",
                      message: "unsupported",
                      retryable: false,
                      admitted: false,
                      details: {},
                    },
                  }),
            });
            if (frame.op === "terminal.attach" && result) {
              const bytes = encoder.encode(
                "Sign-in output from the program\r\n",
              );
              send({
                t: "evt",
                stream: 1,
                name: "stream.snapshot",
                data: {
                  snap: 1,
                  seq: 0,
                  generation: 1,
                  cols: 40,
                  rows: 12,
                  encoding: "vt-replay-1",
                  bytes: bytes.length,
                },
              });
              const message = new Uint8Array(17 + bytes.length);
              message[0] = 1;
              const header = new DataView(message.buffer, 1);
              header.setUint8(0, 2);
              header.setUint8(1, 1);
              header.setUint32(4, 1);
              message.set(bytes, 17);
              channel?.({ index: index++, message });
            }
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

test(
  "an unconfirmed Antigravity subscription explains what to do in Accounts",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    const antigravity: Common_Account = {
      ...account,
      client: "antigravity",
      label: "Google",
      home: {
        ...account.home,
        path: "/home/user/.gemini/antigravity-cli",
        canonical_path: "/home/user/.gemini/antigravity-cli",
      },
      overage: "unknown",
      sign_in: {
        ...account.sign_in,
        state: "unknown",
        source: "none",
        checked_at: null,
      },
    };
    await addCoreBridge(page, coreBridge, { account: antigravity, epoch });
    await page.goto(
      `/?section=settings&settings=accounts#account-${antigravity.id}`,
    );
    const row = page.locator(`li.account#account-${antigravity.id}`);
    const note = row.getByText(
      "Не удалось подтвердить подписку Antigravity. Откройте Antigravity и проверьте вход.",
      { exact: true },
    );
    await expect(note).toBeVisible();
    await expect(
      row.getByText("adehq попробует снова сам.", { exact: true }),
    ).toHaveCount(0);
  },
);

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440]) {
    const text = labels[language];
    test(`a check without a new answer from Claude Code says so, ${language} ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addCoreBridge(page, coreBridge, { account, epoch });
      await page.goto("/?section=settings&settings=accounts");
      const row = page.locator(`li.account#account-${account.id}`);
      const more = row.getByRole("button", { name: text.more, exact: true });
      const check = row.getByRole("button", { name: text.check, exact: true });
      const line = row.getByText(text.line, { exact: true });

      await more.click();
      await expect(line).toHaveCount(0);
      await check.click();
      await expect(line).toBeInViewport({ ratio: 1 });
      await expect(row.locator(".account-chip")).toHaveText(text.chip);
      expect(await checksOf(page)).toBe(1);
      await expectColumns(page);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      for (const [name, target] of [
        ["page", page],
        ["row", row],
      ] as const)
        await shot(target, {
          path: info.outputPath(
            `ade-749-no-new-answer-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
        });

      // The same sign-in with a new time is an answer.
      await page.evaluate(() => {
        (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.answered =
          "2026-12-25T02:01:00.000Z";
      });
      await more.click();
      await check.click();
      await expect.poll(() => checksOf(page)).toBe(2);
      await more.click();
      await expect(check).toBeEnabled();
      await expect(line).toHaveCount(0);
      await expect(row.locator(".account-chip")).toHaveText(text.chip);
    });
  }

/** The core's answer to a check that asked nobody: it names the settings file and why. */
function nameSettings(settings: { path: string; reason: string }) {
  interface Given {
    message: unknown;
  }
  type Take = (given: Given) => void;
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: { transformCallback(take: Take): number };
    }
  ).__TAURI_INTERNALS__;
  const register = bridge.transformCallback;
  bridge.transformCallback = (take) =>
    register((given) => {
      const { message } = given;
      if (!(message instanceof Uint8Array) || message[0] !== 0)
        return take(given);
      const frame = JSON.parse(
        new TextDecoder().decode(message.subarray(1)),
      ) as { t: string; result?: { account?: object } };
      // Only the answer to a check has one account.
      if (frame.t !== "res" || !frame.result?.account) return take(given);
      const payload = new TextEncoder().encode(
        JSON.stringify({ ...frame, result: { ...frame.result, settings } }),
      );
      const named = new Uint8Array(payload.length + 1);
      named.set(payload, 1);
      take({ ...given, message: named });
    });
}

const inTheWay = [
  {
    reason: "unreadable",
    file: "/home/user/.claude/settings.json",
    ru: "Не проверено: adehq не может прочитать файл настроек /home/user/.claude/settings.json. Исправьте или уберите его и проверьте ещё раз.",
    en: "Not checked: adehq cannot read the settings file /home/user/.claude/settings.json. Mend or remove it and check again.",
  },
  {
    reason: "names_key",
    file: "C:\\Program Files\\ClaudeCode\\managed-settings.d\\10-company-policy.json",
    ru: "В файле настроек C:\\Program Files\\ClaudeCode\\managed-settings.d\\10-company-policy.json задан ключ API, и работу на этом аккаунте оплачивает он. Чтобы платила подписка, уберите ключ и проверьте вход ещё раз.",
    en: "The settings file C:\\Program Files\\ClaudeCode\\managed-settings.d\\10-company-policy.json sets an API key, and that key pays for the work on this account. To have the subscription pay, remove the key and check the sign-in again.",
  },
  {
    reason: "names_key_command",
    file: "/home/user/.claude/settings.json",
    ru: "В файле настроек /home/user/.claude/settings.json указана команда, которая выдаёт ключ API, и работу на этом аккаунте оплачивает этот ключ. Чтобы платила подписка, уберите команду и проверьте вход ещё раз.",
    en: "The settings file /home/user/.claude/settings.json names a command that gives an API key, and that key pays for the work on this account. To have the subscription pay, remove the command and check the sign-in again.",
  },
] as const;

for (const [language, width] of [["ru", 390]] as const)
  for (const { reason, file, ...line } of inTheWay)
    test(`a check names the settings file that is ${reason}, ${language} ${width}`, async ({
      page,
    }, info) => {
      const text = labels[language];
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addCoreBridge(page, coreBridge, { account, epoch });
      await page.addInitScript(nameSettings, { path: file, reason });
      await page.goto("/?section=settings&settings=accounts");
      const row = page.locator(`li.account#account-${account.id}`);
      await expect(row).toBeVisible();
      // A key is an answer with a new time. A file that cannot be read is none.
      if (reason !== "unreadable")
        await page.evaluate(() => {
          (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.answered =
            "2026-12-25T02:01:00.000Z";
        });
      await row.getByRole("button", { name: text.more, exact: true }).click();
      await row.getByRole("button", { name: text.check, exact: true }).click();
      await expect(
        row.getByText(line[language], { exact: true }),
      ).toBeInViewport({ ratio: 1 });
      await expect(row.getByText(text.line, { exact: true })).toHaveCount(0);
      await expectColumns(page);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      for (const [name, target] of [
        ["page", page],
        ["row", row],
      ] as const)
        await shot(target, {
          path: info.outputPath(
            `ade-967-${reason}-${name}-${language}-${width}.png`,
          ),
          animations: "disabled",
        });
    });

const clientChecks = [
  {
    client: "claude_code",
    name: "Claude Code",
    installed: false,
    language: "ru",
    line: "Claude Code не найден на этом компьютере.",
  },
  {
    client: "codex",
    name: "Codex",
    installed: false,
    language: "ru",
    line: "Codex не найден на этом компьютере.",
  },
  {
    client: "antigravity",
    name: "Antigravity",
    installed: false,
    language: "en",
    line: "Antigravity was not found on this computer.",
  },
  {
    client: "codex",
    name: "Codex",
    installed: true,
    language: "en",
    line: "Codex has not given a new answer yet. Check again in a minute.",
  },
  {
    client: "antigravity",
    name: "Antigravity",
    installed: true,
    language: "ru",
    line: "Antigravity пока не дал нового ответа. Проверьте ещё раз через минуту.",
  },
] as const;

for (const { client, name, installed, language, line } of clientChecks) {
  test(
    `checking sign-in reports ${installed ? "no answer from" : "a missing"} ${name}`,
    {
      tag: "@nightly-webkit",
      annotation: {
        type: "why-engines",
        description:
          "Chromium checks the press in branch CI and WebKit checks it in the nightly window and phone engine.",
      },
    },
    async ({ page }, info) => {
      const text = labels[language];
      const label = language === "ru" ? "Рабочий" : "Work";
      await page.setViewportSize({ width: 390, height: 844 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addCoreBridge(page, coreBridge, {
        account: { ...account, client, label },
        epoch,
      });
      await page.goto("/?section=settings&settings=accounts");
      const section = page.getByRole("region", { name, exact: true });
      const row = section.locator(`li.account#account-${account.id}`);
      const more = row.getByRole("button", {
        name: language === "ru" ? `Действия: ${label}` : `Actions: ${label}`,
        exact: true,
      });
      const check = row.getByRole("button", { name: text.check, exact: true });
      const notice = row.getByText(line, { exact: true });

      await expect(
        section.getByText(language === "ru" ? "Установлен" : "Installed", {
          exact: true,
        }),
      ).toBeVisible();
      // The program can go away while this page is open.
      const detections = await page.evaluate((value) => {
        const bridge = (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE;
        bridge.installed = value;
        return bridge.detections;
      }, installed);
      await expect(notice).toHaveCount(0);
      await more.click();
      await check.click();
      await expect(notice).toBeVisible();
      await expect(row.locator(".account-chip")).toHaveText(text.chip);
      expect(await checksOf(page)).toBe(1);
      expect(
        await page.evaluate(
          () =>
            (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.detections,
        ),
      ).toBe(detections + 1);

      const scenario = installed ? "no-answer" : "missing";
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(row, {
        path: info.outputPath(
          `ade-839-${client}-${scenario}-${language}-390.png`,
        ),
        animations: "disabled",
      });
      await page.setViewportSize({ width: 1440, height: 900 });
      await shot(row, {
        path: info.outputPath(
          `ade-839-${client}-${scenario}-${language}-1440.png`,
        ),
        animations: "disabled",
      });

      await page.evaluate(() => {
        const bridge = (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE;
        bridge.installed = true;
        bridge.answered = "2026-12-25T02:01:00.000Z";
      });
      await more.click();
      await check.click();
      await expect.poll(() => checksOf(page)).toBe(2);
      await more.click();
      await expect(check).toBeEnabled();
      await expect(notice).toHaveCount(0);
      expect(
        await page.evaluate(
          () =>
            (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.detections,
        ),
      ).toBe(detections + 1);
    },
  );
}

async function openSignInForViewport(
  page: Page,
  width: number,
  height: number,
) {
  let releaseFont: (() => void) | undefined;
  const holdFont = async (route: Route) => {
    await new Promise<void>((resolve) => {
      const limit = setTimeout(() => releaseFont?.(), 10_000);
      releaseFont = () => {
        clearTimeout(limit);
        releaseFont = undefined;
        resolve();
      };
    });
    await route.continue();
  };
  await page.route("**/fonts/ade-terminal-symbols-regular.woff2", holdFont);
  await page.setViewportSize({ width, height });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
    window.ADE_RENDERER = "dom";
  });
  await addCoreBridge(page, coreBridge, {
    account: {
      ...account,
      label: "Рабочий",
      sign_in: { ...account.sign_in, state: "signed_out" },
    },
    epoch,
    acceptTerminalResize: true,
  });
  await page.goto("/?section=settings&settings=accounts");
  const row = page.locator("#account-" + account.id);
  const more = row.getByRole("button", { name: "Действия: Рабочий" });
  await more.click();
  await row.getByRole("button", { name: "Войти", exact: true }).click();
  const panel = row.getByRole("region", { name: "Терминал входа: Рабочий" });
  const heading = panel.getByRole("heading");
  const screen = panel.locator(".terminal-screen");
  await expect.poll(() => Boolean(releaseFont)).toBe(true);
  await expect(heading).toBeFocused();
  await expect(screen.locator(".xterm-screen")).toHaveCount(0);
  const headingTop = () =>
    heading.evaluate((element) => element.getBoundingClientRect().top);
  const scrollPosition = () =>
    heading.evaluate((element) => {
      const positions: number[] = [];
      for (
        let parent = element.parentElement;
        parent;
        parent = parent.parentElement
      )
        positions.push(parent.scrollTop);
      return positions;
    });
  const scrollPage = async (top: number) =>
    heading.evaluate((element, next) => {
      for (
        let parent = element.parentElement;
        parent;
        parent = parent.parentElement
      ) {
        if (
          parent === document.scrollingElement ||
          (parent.scrollHeight > parent.clientHeight &&
            /^(auto|scroll)$/.test(getComputedStyle(parent).overflowY))
        ) {
          const previous = parent.scrollTop;
          parent.scrollTop = next;
          return previous;
        }
      }
      throw new Error("The sign-in page has no scroll container");
    }, top);
  return {
    heading,
    screen,
    more,
    headingTop,
    scrollPosition,
    scrollPage,
    releaseTerminal() {
      if (!releaseFont) throw new Error("The font hold expired before release");
      releaseFont();
    },
  };
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(
    `sign-in reveals a late terminal at ${width}×${height}`,
    {
      annotation: [
        {
          type: "why-widths",
          description:
            "The phone document and the minimum-height desktop pane scroll differently.",
        },
        {
          type: "why-engines",
          description:
            "The Chromium and WebKit focus and scroll implementations lay out a late terminal differently.",
        },
      ],
    },
    async ({ page }, info) => {
      const { heading, screen, releaseTerminal, headingTop, scrollPage } =
        await openSignInForViewport(page, width, height);
      releaseTerminal();
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      await expect(screen).toBeInViewport({ ratio: 0.99 });
      await expect(heading).toBeInViewport({ ratio: 1 });
      await expect(heading).toBeFocused();
      const output = screen.locator(".xterm-rows");
      await expect(output).toContainText("Sign-in output from the program");
      if (info.project.name === "webkit")
        await shot(page, { path: info.outputPath(`ade-885-${width}.png`) });

      const inView = await headingTop();
      const scrollTop = await scrollPage(0);
      await expect.poll(headingTop).toBeGreaterThan(inView + 100);
      await expect(screen).not.toBeInViewport();
      await scrollPage(scrollTop);
      await expect(output).toBeInViewport();
      await expect(output).toContainText("Sign-in output from the program");
    },
  );
}

test(
  "a sign-in terminal already in view does not move the page",
  { tag: "@webkit" },
  async ({ page }) => {
    const { screen, releaseTerminal, scrollPosition } =
      await openSignInForViewport(page, 1440, 1200);
    const position = await scrollPosition();
    releaseTerminal();
    // The screen reports its layout before the terminal starts attaching.
    await expect(screen).toHaveAttribute("data-attachment", "attached");
    await expect(screen).toBeInViewport({ ratio: 0.99 });
    await expect.poll(scrollPosition).toEqual(position);
  },
);

for (const action of ["scroll", "move focus"] as const) {
  test(
    `a late sign-in terminal does not move the page after the person chose to ${action}`,
    { tag: "@webkit" },
    async ({ page }) => {
      const {
        heading,
        screen,
        more,
        releaseTerminal,
        headingTop,
        scrollPosition,
        scrollPage,
      } = await openSignInForViewport(page, 390, 844);
      if (action === "scroll") {
        const before = await headingTop();
        await scrollPage(220);
        await expect.poll(headingTop).toBeLessThan(before - 100);
        await expect(heading).toBeFocused();
      } else {
        await more.focus();
        await expect(more).toBeFocused();
      }
      const position = await scrollPosition();
      releaseTerminal();
      // Wait past the screen's opportunity to reveal itself.
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      await expect.poll(scrollPosition).toEqual(position);
      await expect(screen).not.toBeInViewport({ ratio: 0.99 });
      if (action === "move focus") await expect(more).toBeFocused();
    },
  );
}

const signedInResult = "Вход выполнен, можно запускать агентов.";
const checkingResult = "Проверяем вход";
const incompleteResult = "Вход не завершён";

async function openSignIn(
  page: Page,
  client: Common_Account["client"],
  signIn: Partial<Common_Account["sign_in"]>,
  overage: Common_Account["overage"] = "none",
) {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
    localStorage.setItem("ade.ui.terminal-screen-reader.v1", "true");
    window.ADE_RENDERER = "dom";
  });
  await addCoreBridge(page, coreBridge, {
    account: {
      ...account,
      client,
      label: "Рабочий",
      overage,
      sign_in: { ...account.sign_in, ...signIn },
    },
    epoch,
  });
  await page.goto("/?section=settings&settings=accounts");
  const row = page.locator("#account-" + account.id);
  if (client !== "open_code2")
    await row.getByRole("button", { name: "Действия: Рабочий" }).click();
  await row.getByRole("button", { name: "Войти", exact: true }).click();
  const tab = row.getByRole("region", { name: "Терминал входа: Рабочий" });
  await expect(tab).toBeVisible();
  await expect(tab.locator(".xterm-accessibility-tree")).toContainText(
    "Sign-in output from the program",
  );
  return { row, tab };
}

async function endSignIn(page: Page, status: Common_ExitStatus) {
  await page.evaluate(
    (status) =>
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.finishSignIn(
        status,
      ),
    status,
  );
}

async function reportSignIn(
  page: Page,
  signIn: Partial<Common_Account["sign_in"]>,
) {
  await page.evaluate(
    (signIn) =>
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.reportSignIn(
        signIn,
      ),
    signIn,
  );
}

async function signInFrames(
  page: Page,
  row: ReturnType<Page["locator"]>,
  info: TestInfo,
  result: string,
) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  for (const width of [390, 800, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    if (result === "incomplete") {
      const screen = row.locator(".terminal-screen");
      await screen.scrollIntoViewIfNeeded();
      await expect(
        screen.locator(".xterm-rows").getByText(/Sign-in output/),
      ).toBeVisible();
    }
    await shot(row, {
      path: info.outputPath("ade-847-" + result + "-" + width + ".png"),
      animations: "disabled",
    });
  }
}

test("@chromium an account just signed in to is asked about extra charges, and any other press passes it by", async ({
  page,
}) => {
  const { row } = await openSignIn(
    page,
    "claude_code",
    { state: "signed_out" },
    "unknown",
  );
  await endSignIn(page, { kind: "unix_code", code: 0 });
  await reportSignIn(page, { state: "signed_in", identity: "Fixture User" });
  const question = row.getByText(
    "Не проверено, возможна ли на этом аккаунте доплата после лимита.",
    { exact: true },
  );
  await expect(question).toBeVisible();
  await row.getByRole("button", { name: "Проверить", exact: true }).click();
  const dialog = page.getByRole("dialog", {
    name: "Возможна ли доплата на «Рабочий» после лимита?",
    exact: true,
  });
  const answers = dialog.getByRole("group", { name: "Рабочий", exact: true });
  await expect(
    answers.getByRole("radio", { name: "Не проверено" }),
  ).toBeChecked();
  await dialog.getByRole("button", { name: "Не сейчас", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(question).toHaveCount(0);
  await expect(row).toBeFocused();
});

test(
  "ADE-1023 open account details keep one charge announcement after sign-in",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { row } = await openSignIn(
      page,
      "claude_code",
      { state: "signed_out" },
      "unknown",
    );
    const details = row.getByRole("button", {
      name: "Подробнее: Рабочий",
      exact: true,
    });
    if ((await details.getAttribute("aria-expanded")) === "false")
      await details.click();
    await expect(details).toHaveAttribute("aria-expanded", "true");

    await endSignIn(page, { kind: "unix_code", code: 0 });
    await reportSignIn(page, { state: "signed_in", identity: "Fixture User" });
    const words = ru.accounts.extraCharges;
    const status = row.getByRole("status").filter({ hasText: words.unchecked });
    await expect(status).toHaveCount(1);
    await expect(row.getByText(words.unchecked, { exact: true })).toHaveCount(
      1,
    );
    await expect(
      row.getByRole("button", { name: words.check, exact: true }),
    ).toHaveCount(1);
  },
);

test(
  "a previously signed-out account succeeds when its check confirms sign-in after a nonzero exit",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const { row, tab } = await openSignIn(page, "codex", {
      state: "signed_out",
    });
    await endSignIn(page, { kind: "windows_code", code: 1 });
    await expect(tab).toBeVisible();
    await expect(row.getByText(checkingResult, { exact: true })).toBeVisible();
    await expect(
      row.getByText("Сессия завершена", { exact: true }),
    ).toHaveCount(0);
    await expect(tab.locator(".terminal-status")).toHaveCount(0);
    await reportSignIn(page, {
      state: "signed_in",
      identity: "Fixture User",
    });
    await expect(tab).toHaveCount(0);
    const result = row.getByText(signedInResult, { exact: true });
    await expect(result).toHaveAttribute("role", "status");
    await expect(row).toBeFocused();
    await signInFrames(page, row, info, "confirmed");
    await expect(result).toBeVisible();
    await row.getByRole("button", { name: "Подробнее: Рабочий" }).click();
    await expect(result).toHaveCount(0);
  },
);

test(
  "a zero exit without sign-in confirmation retains the output",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const { row, tab } = await openSignIn(page, "claude_code", {
      state: "signed_out",
    });
    await endSignIn(page, { kind: "unix_code", code: 0 });
    await reportSignIn(page, { state: "unknown" });
    await expect(
      row.getByText(incompleteResult, { exact: true }),
    ).toBeVisible();
    await expect(
      row.getByText("Сессия завершена", { exact: true }),
    ).toHaveCount(0);
    await expect(tab.locator(".xterm-accessibility-tree")).toContainText(
      "Sign-in output from the program",
    );
    const retry = row.getByRole("button", { name: "Войти ещё раз" });
    await expect(retry).toBeVisible();
    await signInFrames(page, row, info, "incomplete");
    await expect(tab.locator(".terminal-status")).toHaveCount(0);
    await tab.locator(".xterm-helper-textarea").press("Control+Shift+F6");
    await expect(retry).toBeFocused();
    await row.getByRole("button", { name: "Закрыть", exact: true }).click();
    await expect(tab).toHaveCount(0);
    await expect(row).toBeFocused();
  },
);

for (const outcome of [
  {
    client: "codex",
    state: "signed_in",
    before: "First User",
    after: "First User",
    line: "Вход не завершён. Прежний вход остался.",
  },
  {
    client: "codex",
    state: "signed_in",
    before: "First User",
    after: "Second User",
    line: signedInResult,
  },
  {
    client: "qwen_code",
    state: "configured",
    before: null,
    after: null,
    line: "Вход не завершён. В аккаунте есть действующий вход.",
  },
] as const) {
  test(
    "an ended sign-in reports " +
      (outcome.line === signedInResult
        ? "a changed identity"
        : "an active prior sign-in for " + outcome.client),
    { tag: "@webkit" },
    async ({ page }) => {
      const { row, tab } = await openSignIn(page, outcome.client, {
        state: outcome.state,
        identity: outcome.before,
      });
      if (outcome.client === "qwen_code")
        await tab
          .getByRole("button", { name: "Отключить", exact: true })
          .click();
      await endSignIn(page, { kind: "unix_code", code: 1 });
      await reportSignIn(page, {
        state: outcome.state,
        identity: outcome.after,
      });
      const result =
        outcome.line === signedInResult
          ? row.getByRole("status").filter({ hasText: signedInResult })
          : row.getByText(outcome.line, { exact: true });
      await expect(result).toBeVisible();
      if (outcome.line === signedInResult) {
        await expect(tab).toHaveCount(0);
        await expect(result).toContainText("Second User");
        await expect(row.locator(".account-chip")).toHaveAttribute(
          "title",
          /Second User/,
        );
      } else {
        await expect(tab).toBeVisible();
        await expect(tab.locator(".terminal-attach")).toHaveCount(0);
        await tab.getByRole("button", { name: "Войти ещё раз" }).click();
        await expect(tab).toBeVisible();
        await expect(row.getByText(outcome.line, { exact: true })).toHaveCount(
          0,
        );
      }
    },
  );
}

test(
  "OpenCode accepts its own zero exit",
  { tag: "@webkit" },
  async ({ page }) => {
    const { row, tab } = await openSignIn(page, "open_code2", {
      state: "unknown",
    });
    await endSignIn(page, { kind: "windows_code", code: 0 });
    await expect(row.getByText(signedInResult, { exact: true })).toBeVisible();
    await expect(tab).toHaveCount(0);
    await expect(row).toBeFocused();
  },
);

test(
  "the post-exit check has a bounded wait",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.clock.install({ time: new Date("2026-12-25T02:00:10.000Z") });
    const { row, tab } = await openSignIn(page, "claude_code", {
      state: "signed_out",
    });
    await endSignIn(page, { kind: "unix_code", code: 0 });
    await expect(row.getByText(checkingResult, { exact: true })).toBeVisible();
    await page.clock.fastForward(45_001);
    await expect(
      row.getByText(incompleteResult, { exact: true }),
    ).toBeVisible();
    await expect(tab).toBeVisible();
    await expect(
      row.getByRole("button", { name: "Войти ещё раз" }),
    ).toBeEnabled();
  },
);

test(
  "the post-exit check ends its wait when the home is refused",
  { tag: "@webkit" },
  async ({ page }) => {
    const { tab } = await openSignIn(page, "claude_code", {
      state: "signed_out",
    });
    await endSignIn(page, { kind: "unix_code", code: 0 });
    await expect(tab.getByText(checkingResult, { exact: true })).toBeVisible();
    await page.evaluate(() => {
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.refuseHome();
    });
    await expect(
      tab.getByText(incompleteResult, { exact: true }),
    ).toBeVisible();
    await expect(
      tab.getByRole("button", { name: "Войти ещё раз" }),
    ).toBeVisible();
  },
);

for (const elapsed of [1_000, 45_001]) {
  test(
    `the page returns after ${elapsed} ms of a post-exit check`,
    { tag: "@webkit" },
    async ({ page }) => {
      await page.clock.install({ time: new Date("2026-12-25T03:00:00.000Z") });
      const { row, tab } = await openSignIn(page, "claude_code", {
        state: "signed_out",
      });
      await endSignIn(page, { kind: "unix_code", code: 0 });
      const checking = tab.getByText(checkingResult, { exact: true });
      const incomplete = tab.getByText(incompleteResult, { exact: true });
      await expect(checking).toBeVisible();
      const away = await page.evaluate(() => {
        window.dispatchEvent(new Event("blur"));
        return Date.now();
      });
      // A suspended page's wall clock advances before its waiting timer runs.
      await page.clock.setSystemTime(away + elapsed);
      await page.evaluate(() => window.dispatchEvent(new Event("focus")));
      if (elapsed === 1_000) {
        await expect(checking).toBeVisible();
        await expect(incomplete).toHaveCount(0);
        await reportSignIn(page, { state: "signed_in" });
        await expect(
          row.getByText(signedInResult, { exact: true }),
        ).toBeVisible();
        await expect(tab).toHaveCount(0);
      } else {
        await expect(incomplete).toBeVisible();
        await expect(checking).toHaveCount(0);
        await expect(
          tab.getByRole("button", { name: "Войти ещё раз" }),
        ).toBeVisible();
      }
    },
  );
}

test(
  "a nonzero exit cannot confirm a sign-in when the preceding state was unknown",
  { tag: "@webkit" },
  async ({ page }) => {
    const { row, tab } = await openSignIn(page, "claude_code", {
      state: "unknown",
      checked_at: null,
    });
    await endSignIn(page, { kind: "unix_code", code: 1 });
    await reportSignIn(page, { state: "signed_in" });
    await expect(
      tab.getByText("Вход не завершён. В аккаунте есть действующий вход.", {
        exact: true,
      }),
    ).toBeVisible();
    await expect(row.getByText(signedInResult, { exact: true })).toHaveCount(0);
  },
);

test(
  "a positive check can confirm a sign-in after an expired one and a nonzero exit",
  { tag: "@webkit" },
  async ({ page }) => {
    const { row, tab } = await openSignIn(page, "claude_code", {
      state: "expired",
    });
    await endSignIn(page, { kind: "unix_code", code: 1 });
    await reportSignIn(page, { state: "signed_in" });
    await expect(row.getByText(signedInResult, { exact: true })).toBeVisible();
    await expect(tab).toHaveCount(0);
  },
);

test(
  "a late sign-in result leaves focus and text in an open account form",
  { tag: "@webkit" },
  async ({ page }) => {
    const { row, tab } = await openSignIn(page, "claude_code", {
      state: "signed_out",
    });
    await endSignIn(page, { kind: "unix_code", code: 0 });
    await expect(tab.getByText(checkingResult, { exact: true })).toBeVisible();
    await row.getByRole("button", { name: "Действия: Рабочий" }).click();
    await row.getByRole("button", { name: "Изменить: Рабочий" }).click();
    const name = row.getByRole("textbox", { name: "Название", exact: true });
    await name.fill("Рабочий аккаунт");
    await expect(name).toBeFocused();
    await reportSignIn(page, { state: "signed_in" });
    await expect(tab).toHaveCount(0);
    await expect(name).toBeFocused();
    await expect(name).toHaveValue("Рабочий аккаунт");
  },
);

test(
  "a fresh sign-out clears the success line",
  { tag: "@webkit" },
  async ({ page }) => {
    const { row, tab } = await openSignIn(page, "claude_code", {
      state: "signed_out",
    });
    await endSignIn(page, { kind: "unix_code", code: 0 });
    await reportSignIn(page, { state: "signed_in" });
    await expect(tab).toHaveCount(0);
    const result = row.getByText(signedInResult, { exact: true });
    await expect(result).toBeVisible();
    await reportSignIn(page, { state: "signed_out" });
    await expect(row.locator(".account-chip")).toHaveText("Вход не выполнен");
    await expect(result).toHaveCount(0);
  },
);

test(
  "an unanswered sign-in check updates the installation heading across version events",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addCoreBridge(page, coreBridge, { account, epoch });
    await page.goto("/?section=settings&settings=accounts");
    const section = page.getByRole("region", {
      name: "Claude Code",
      exact: true,
    });
    await expect(
      section.getByText("Установлен", { exact: true }),
    ).toBeVisible();
    await page.evaluate(() => {
      const bridge = (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE;
      bridge.reportVersion("2.1.0");
      bridge.installed = false;
    });
    await expect(
      section.getByText("Установлен, версия 2.1.0", { exact: true }),
    ).toBeVisible();
    const row = section.locator("li.account");
    await row
      .getByRole("button", { name: labels.ru.more, exact: true })
      .click();
    await row
      .getByRole("button", { name: labels.ru.check, exact: true })
      .click();
    await expect(
      row.getByText("Claude Code не найден на этом компьютере.", {
        exact: true,
      }),
    ).toBeVisible();
    await expect(
      section.getByText("Не установлен", { exact: true }),
    ).toBeVisible();
    await page.evaluate(() => {
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.reportVersion(
        "2.1.1",
      );
    });
    await expect(
      section.getByText("Не установлен", { exact: true }),
    ).toBeVisible();
    await expect(section.getByText(/Установлен, версия/)).toHaveCount(0);
    expect(
      await page.evaluate(
        () =>
          (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.detections,
      ),
    ).toBe(2);
  },
);

test(
  "ADE-1023 Antigravity and Codex offer the same charges dialog after registration and a sign-in check",
  { tag: "@nightly-webkit" },
  async ({ context }) => {
    for (const [language, words] of [
      ["ru", ru.accounts],
      ["en", en.accounts],
    ] as const) {
      for (const client of ["codex", "antigravity"] as const) {
        const page = await context.newPage();
        const label = "Work subscription";
        try {
          await page.setViewportSize({ width: 390, height: 844 });
          await page.addInitScript(
            (value) => localStorage.setItem("ade.ui.language.v1", value),
            language,
          );
          await addCoreBridge(page, coreBridge, {
            account: { ...account, client, label, overage: "unknown" },
            epoch,
            beforeRegistration: true,
          });
          await page.goto("/?section=settings&settings=accounts");
          await expect(
            page.getByRole("region", {
              name: words.clients[client],
              exact: true,
            }),
          ).toBeVisible();
          await page.evaluate(() => {
            const fixture = (window as unknown as { ADE_BRIDGE: Bridge })
              .ADE_BRIDGE;
            fixture.register();
            fixture.answered = "2026-12-25T02:01:00.000Z";
          });
          const row = page.locator(`#account-${account.id}`);
          const details = row.getByRole("button", {
            name: words.details(label),
            exact: true,
          });
          const check = row.getByRole("button", {
            name: words.extraCharges.check,
            exact: true,
          });
          const dialog = page.getByRole("dialog", {
            name: words.extraCharges.titleForAccount(label),
            exact: true,
          });
          const unsure = dialog.getByRole("radio", {
            name: words.extraCharges.answers.unknown,
            exact: true,
          });
          async function question(after: string) {
            await expect(
              check,
              language + " " + client + " " + after,
            ).toBeVisible();
            await check.click();
            await expect(dialog).toBeVisible();
            await expect(unsure).toBeChecked();
            await dialog
              .getByRole("button", {
                name: words.extraCharges.later,
                exact: true,
              })
              .click();
            await expect(dialog).toHaveCount(0);
          }
          await details.click();
          await question("after registration");
          await details.click();
          await row
            .getByRole("button", { name: words.more(label), exact: true })
            .click();
          await row
            .getByRole("button", {
              name: labels[language].check,
              exact: true,
            })
            .click();
          await expect.poll(() => checksOf(page)).toBe(1);
          await details.click();
          await question("after checking sign-in");
        } finally {
          await page.close();
        }
      }
    }
  },
);
