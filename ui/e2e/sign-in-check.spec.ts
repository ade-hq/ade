// ADE-749: «Проверить вход» while Claude Code gives no new answer. The core then keeps the stored
// sign-in with its time (accounts.md 1.5), and by that time the page tells the person so. The core
// is a bridge in the page: no real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type { Common_Account } from "../src/ipc/wire.generated";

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
}

type Setup = FixtureBuild & { account: Common_Account; epoch: string };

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
  const bridge: Bridge = {
    checks: 0,
    detections: 0,
    installed: true,
    answered: undefined,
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
    args: { topics?: string[] },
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
            accounts: [account],
          },
        };
      }
      case "account.list":
        return { accounts: [account] };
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
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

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
