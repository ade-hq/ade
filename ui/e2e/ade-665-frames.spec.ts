// A probe, never merged: the frames of ADE-665 for the PM. Invented names, no real core.
import { expect, test, type Page } from "@playwright/test";
import type {
  Common_Account,
  Common_Terminal,
  Terminals_PastSession,
} from "../src/ipc/wire.generated";
import { breakable } from "./support/connection";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  agentTerminal,
  mainAccount,
  nightAccount,
  singleId,
  terminals,
  type ControlSetup,
} from "./support/control-core";
import {
  addLateAnswers,
  answerWith,
  refuseFromLoad,
  refuseNoMore,
} from "./support/late-answer";

type Again = {
  /** The window closes its connection, within two seconds. */
  close: () => void;
  /** Its next connection may open. */
  open: () => void;
  /** When it closed the last one, by the page's clock. */
  closed: number;
  /** The past sessions that the core finds; without them it names none. */
  sessions?: Terminals_PastSession[];
};

/**
 * ADE-651: a page that closes its own connection and opens another has no
 * cause to name meanwhile. A phone's page does so when it comes back from the
 * background. Here the window does it by itself: until `close()` the core says
 * that another program holds its store, and once the store is free the window
 * connects anew (`followHeldStore` in `core-source.ts`). Goes after the fake
 * core's own bridge.
 */
function connectsAnew() {
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  let held = true;
  let opens = 0;
  let open = () => {};
  const opened = new Promise<void>((resolve) => {
    open = resolve;
  });
  bridge.transformCallback = (callback) =>
    transformCallback((raw) => {
      const message = (raw as { message?: unknown } | null)?.message;
      if (held && message instanceof Uint8Array && message[0] === 0) {
        const frame = JSON.parse(
          new TextDecoder().decode(message.subarray(1)),
        ) as { result?: { store?: { state: string } } };
        if (frame.result?.store) {
          frame.result.store.state = "locked";
          const body = new TextEncoder().encode(JSON.stringify(frame));
          callback({
            ...(raw as object),
            message: new Uint8Array([0, ...body]),
          });
          return;
        }
      }
      if (again.sessions && message instanceof Uint8Array && message[0] === 0) {
        const frame = JSON.parse(
          new TextDecoder().decode(message.subarray(1)),
        ) as {
          result?: { terminals?: unknown[]; past_sessions?: unknown };
        };
        const { result } = frame;
        if (result?.terminals) {
          result.past_sessions = {
            plan_account_id: null,
            sessions: again.sessions,
          };
          const body = new TextEncoder().encode(JSON.stringify(frame));
          callback({
            ...(raw as object),
            message: new Uint8Array([0, ...body]),
          });
          return;
        }
      }
      callback(raw);
    });
  bridge.invoke = async (command, args) => {
    if (command === "core_close") again.closed = Date.now();
    if (command === "core_open" && opens++ > 0) await opened;
    return invoke(command, args);
  };
  const again: Again = {
    closed: 0,
    close: () => {
      held = false;
    },
    open: () => open(),
  };
  Object.assign(window, { ADE_AGAIN: again });
}

const again = (page: Page, step: "close" | "open") =>
  page.evaluate(
    (name) => (window as unknown as { ADE_AGAIN: Again }).ADE_AGAIN[name](),
    step,
  );

const found = "/home/owner/work/.claude-api";
const stopped = terminals.find(({ id }) => id === agentTerminal)!;
const later = new Date(Date.now() + 3 * 3_600_000).toISOString();
/** The agent of the project, restored at its limit, so that it can move. */
const restored: Common_Terminal = {
  ...stopped,
  state: "exited",
  survivors: "none",
  restore_limit: { resets_at: later },
  agent: {
    ...stopped.agent!,
    session: {
      ...stopped.agent!.session,
      verification: "verified",
      resumable: true,
    },
  },
};
/** The second account takes the session without a charge. */
const free: Common_Account[] = accounts
  .filter(({ id }) => id === mainAccount || id === nightAccount)
  .map((account) => ({ ...account, overage: "none" }));

for (const width of [390, 1440])
  test.describe(`frames, ru ${width}`, () => {
    test.use({ viewport: { width, height: width === 390 ? 844 : 900 } });
    const start = async (page: Page, setup: Partial<ControlSetup> = {}) => {
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        ...setup,
      });
    };
    const frame = async (page: Page, path: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, { path, animations: "disabled" });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    };

    test("the header and the move form", async ({ page }, info) => {
      await addLateAnswers(page);
      await refuseFromLoad(page, ["account.list", "account.move.preview"]);
      await start(page, { terminals: [restored], accounts: free });
      await page.goto(
        `/?project=${singleId}&tab=worktree&terminal=${agentTerminal}`,
      );
      const alert = (words: string) =>
        page
          .getByRole("alert")
          .filter({ hasText: words })
          .filter({ visible: true });
      const unread = alert("Не удалось загрузить аккаунты.");
      await expect(unread).toBeVisible();
      await frame(page, info.outputPath(`ade-665-header-ru-${width}.png`));
      await page
        .locator(".terminal-head")
        .getByRole("button", { name: "Ещё действия" })
        .click();
      await frame(page, info.outputPath(`ade-665-menu-ru-${width}.png`));
      await page.keyboard.press("Escape");
      await refuseNoMore(page, "account.list");
      await unread.getByRole("button", { name: "Повторить" }).click();
      await expect(unread).toHaveCount(0);
      await page
        .locator(".role-tab-limit")
        .getByRole("button", { name: "Сменить аккаунт", exact: true })
        .filter({ visible: true })
        .click();
      await expect(alert("Не удалось проверить")).toBeVisible();
      await frame(page, info.outputPath(`ade-665-billing-ru-${width}.png`));
    });

    test("the project's page without a connection", async ({ page }, info) => {
      await page.clock.install();
      await start(page, { terminals });
      await page.addInitScript(breakable);
      await page.addInitScript(connectsAnew);
      await page.goto(`/?project=${singleId}`);
      const ci = page.locator(".ov-ci .ov-empty");
      await expect(ci).toContainText("CI недоступен");
      await again(page, "close");
      await expect(page.locator('[data-core="connecting"]')).toBeVisible({
        timeout: 10_000,
      });
      await page.clock.fastForward(4_100);
      await expect(page.locator(".single-agent-card .ov-empty")).toBeVisible();
      await page
        .locator(".ov-ci")
        .evaluate((element) => element.scrollIntoView({ block: "center" }));
      await frame(page, info.outputPath(`ade-665-away-ru-${width}.png`));
      await expect(ci).toHaveText("нет данных Нет связи с ядром adehq.");
    });

    test("the form of a folder with its key", async ({ page }, info) => {
      await addLateAnswers(page);
      await start(page);
      await page.goto("/");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await answerWith(page, "account.detect", {
        clients: [
          {
            client: "claude_code",
            installed: true,
            program: "/usr/bin/claude",
            version: null,
            home_variable: null,
            default_home: "/home/owner/.claude",
            multi_account: true,
            checked_at: new Date().toISOString(),
          },
        ],
        candidates: [
          {
            client: "claude_code",
            path: found,
            found_by: "scan",
            exists: true,
            account_id: null,
            generator: null,
          },
        ],
        scan_partial: false,
      });
      await answerWith(page, "account.probe_home", {
        sign_in: {
          state: "signed_in",
          source: "vendor_status",
          method: "api_key",
          identity: null,
          plan: null,
          expires_at: null,
          checked_at: new Date().toISOString(),
        },
      });
      // In the same page: a load would forget the answers.
      await page.evaluate(() => {
        history.pushState(null, "", "/?section=settings&settings=accounts");
        dispatchEvent(new PopStateEvent("popstate"));
      });
      const card = page.locator(
        'section.accounts-client[data-client="claude_code"]',
      );
      await card.getByRole("button", { name: "Найдено: 1" }).click();
      await card
        .getByRole("button", { name: `Проверить вход в папке ${found}` })
        .click();
      await expect(card.locator(".candidate-who")).not.toBeEmpty();
      await card
        .getByRole("button", { name: `Добавить папку ${found}` })
        .click();
      await card
        .getByRole("radio", { name: "Ключ API, оплата по использованию" })
        .check();
      const note = card.getByText(
        "adehq не хранит ключи. Ключ уже настроен в этой папке.",
        { exact: true },
      );
      await note.evaluate((element) =>
        element.scrollIntoView({ block: "center" }),
      );
      await frame(page, info.outputPath(`ade-665-key-ru-${width}.png`));
      await expect(note).toBeVisible();
    });
  });
