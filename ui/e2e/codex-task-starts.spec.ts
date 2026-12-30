import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  roles,
  teamId,
  teamProject,
  terminals,
  updateAccount,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { repeatEnterOn } from "./support/held-enter";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

type Start = Result<"agent.codex_task_starts">["starts"][number];
type Language = "ru" | "en";

interface CodexScene {
  seen: { op: string; args: { start_id?: string; action?: string } }[];
  reads: number;
  remove(id: string): void;
  refuseRelease(id: string): void;
}

declare global {
  interface Window {
    ADE_CODEX_SCENE: CodexScene;
  }
}

const taskId = "01a254bc-f780-7006-8006-5eed00000901";
const startId = "01a254bc-f780-7006-8006-5eed00000902";
const secondId = "01a254bc-f780-7006-8006-5eed00000903";
const setupId = "01a254bc-f780-7006-8006-5eed00000904";
const secondTaskId = "01a254bc-f780-7006-8006-5eed00000905";
const taskTitle = { ru: "Обновить справку", en: "Update the help page" };
const account = {
  ...accounts[0]!,
  client: "codex" as const,
  label: "Willow",
  overage: "none" as const,
  sign_in: { ...accounts[0]!.sign_in, method: "chatgpt" as const },
};
const worker = terminals.find(({ id }) => id === workerTerminal)!;
const codexModel = "gpt-5.6";
const stoppedWorker: Common_Terminal = {
  ...worker,
  state: "exited",
  exit: {
    status: { kind: "unix_code", code: 1 },
    reason: "exited",
    forced: false,
    at: ago(10),
  },
  agent: {
    ...worker.agent!,
    client: "codex",
    model: codexModel,
    state: "ended",
    state_since: ago(10),
  },
};
const setupTerminal: Common_Terminal = {
  ...worker,
  id: setupId,
  title: "Codex",
  title_user: "Codex",
  position: 1,
  shell: { program: "/usr/bin/codex", args: [] },
  accounts: [{ client: "codex", account_id: account.id, resolved_by: "role" }],
};
delete setupTerminal.agent;
const start: Start = {
  start_id: startId,
  project_id: teamId,
  role_id: workerRole,
  task_id: taskId,
  account_id: account.id,
  state: "waiting",
};
const another: Start = { ...start, start_id: secondId, task_id: secondTaskId };

async function scene(
  page: Page,
  initial: Start[],
  language: Language,
  width: number,
  { failFirstRead = false, startTerms = false } = {},
) {
  await page.setViewportSize({ width, height: 900 });
  const base = nothingWaits();
  await addControlCore(page, {
    available: true,
    approvals: [],
    consents: [],
    sessions: [],
    accounts: [account],
    ...(startTerms && {
      launches: ["started"],
      roles: roles.map((role) =>
        role.id === workerRole
          ? { ...role, client: "codex", model: codexModel, state: "ended" }
          : role,
      ),
      planPreviews: {
        [workerRole]: {
          outcome: null,
          active: null,
          next: {
            account_id: account.id,
            client: account.client,
            model: codexModel,
            transition: "start",
          },
          reason: null,
          retry_at: null,
          limits: [],
          auto_move: false,
          skipped: [],
          choice: {
            account_id: account.id,
            client: account.client,
            applies: true,
            reason: null,
            retry_at: null,
          },
        },
      },
    }),
    waiting: {
      ...base.waiting,
      terminals: [startTerms ? stoppedWorker : worker, setupTerminal],
      tasks: everythingWaits().waiting.tasks.map((task, index) => ({
        ...task,
        id: index === 0 ? taskId : secondTaskId,
        title:
          index === 0
            ? taskTitle[language]
            : language === "ru"
              ? "Проверить настройки"
              : "Check the settings",
        step: "worker" as const,
      })),
    },
  });
  await page.addInitScript(
    ({ initial, language, terminal, failFirstRead }) => {
      interface Bridge {
        invoke(command: string, args: unknown): Promise<unknown>;
        transformCallback(callback: (message: unknown) => void): number;
      }
      type Request = {
        id: number;
        op: string;
        args: { start_id?: string; action?: string };
      };
      const state = [...initial];
      const seen: Request[] = [];
      const asked = new Map<number, Request>();
      const decode = new TextDecoder();
      const encode = new TextEncoder();
      const host = window as Window & { __TAURI_INTERNALS__?: Bridge };
      localStorage.setItem("ade.ui.language.v1", language);
      const fixture: CodexScene = {
        seen,
        reads: 0,
        remove(id) {
          const index = state.findIndex(({ start_id }) => start_id === id);
          if (index >= 0) state.splice(index, 1);
        },
        refuseRelease(id) {
          const order = state.find(({ start_id }) => start_id === id);
          if (order?.state !== "starting")
            throw new Error(
              "The release must be accepted before it is refused",
            );
          order.state = "reorder";
          order.blocker = {
            code: "conflict",
            details: {
              reason: "codex_hook_payment_changed",
              account_id: order.account_id,
            },
            message:
              "The account’s payment terms changed. Order the start again",
            retryable: false,
            admitted: false,
          };
        },
      };
      Object.assign(window, { ADE_CODEX_SCENE: fixture });
      function wrap(bridge: Bridge): Bridge {
        return {
          ...bridge,
          invoke(command, body) {
            if (
              command === "core_send" &&
              body instanceof Uint8Array &&
              body[0] === 0
            ) {
              const request = JSON.parse(
                decode.decode(body.subarray(1)),
              ) as Request;
              if (request.op?.startsWith("agent.codex_task_")) {
                asked.set(request.id, request);
                seen.push(request);
              }
            }
            return bridge.invoke(command, body);
          },
          transformCallback(callback) {
            return bridge.transformCallback((raw) => {
              const chunk = raw as { index: number; message?: Uint8Array };
              if (
                !(chunk.message instanceof Uint8Array) ||
                chunk.message[0] !== 0
              ) {
                callback(raw);
                return;
              }
              const frame = JSON.parse(
                decode.decode(chunk.message.subarray(1)),
              ) as {
                t: string;
                id: number;
                features: string[];
              };
              const request = asked.get(frame.id);
              if (frame.t === "welcome") {
                frame.features.push("codex_task_starts");
              } else if (frame.t === "res" && request) {
                asked.delete(frame.id);
                const index = state.findIndex(
                  ({ start_id }) => start_id === request.args.start_id,
                );
                let result: object;
                let failed = false;
                switch (request.op) {
                  case "agent.codex_task_starts":
                    fixture.reads += 1;
                    failed = failFirstRead && fixture.reads === 1;
                    result = { starts: state };
                    break;
                  case "agent.codex_task_setup":
                    for (const order of state)
                      order.setup_terminal_id = terminal.id;
                    result = { terminal };
                    break;
                  case "agent.codex_task_start_action": {
                    const order = state[index];
                    if (index >= 0 && request.args.action === "cancel")
                      state.splice(index, 1);
                    else if (order)
                      order.state =
                        request.args.action === "decline"
                          ? "declined"
                          : "starting";
                    result = {};
                    break;
                  }
                  default:
                    throw new Error(`Unexpected Codex request: ${request.op}`);
                }
                if (!failed)
                  Object.assign(frame, { ok: true, error: undefined, result });
              } else {
                callback(raw);
                return;
              }
              const payload = encode.encode(JSON.stringify(frame));
              const message = new Uint8Array(payload.length + 1);
              message.set(payload, 1);
              callback({ ...chunk, message });
            });
          },
        };
      }
      let internals = host.__TAURI_INTERNALS__;
      if (internals) internals = wrap(internals);
      Object.defineProperty(host, "__TAURI_INTERNALS__", {
        configurable: true,
        get: () => internals,
        set: (bridge: Bridge) => {
          internals = wrap(bridge);
        },
      });
    },
    { initial, language, terminal: setupTerminal, failFirstRead },
  );
  await page.goto(`/?section=overview&waiting=${startId}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

function row(page: Page, id = startId) {
  return page.locator(`[data-waiting="${id}"]`);
}

async function frame(page: Page, info: TestInfo, name: string) {
  await shot(page, { path: info.outputPath(`${name}.png`) });
}

test("a Codex hook notice opens the named order and its setup tab @webkit", async ({
  page,
}, info) => {
  info.annotations.push({
    type: "why-engines",
    description:
      "Waiting-row focus and setup-terminal navigation at desktop and phone widths.",
  });
  await scene(page, [start], "ru", 390);
  await expect(row(page), "the held order is in Waiting for you").toBeVisible();
  await expect(row(page)).toHaveAttribute("data-from-notice", "");
  await expect(row(page)).toContainText(teamProject.name);
  await expect(row(page)).toContainText(account.label);
  await expect(row(page)).toContainText(
    ru.waiting.codexStarts.waiting(
      ru.waiting.codexStarts.taskTitle(taskTitle.ru),
    ),
  );
  await frame(page, info, "ade-1123-waiting-ru-390");
  for (const width of [1024, 1200, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(row(page)).toBeVisible();
    await frame(page, info, `ade-1123-waiting-ru-${width}`);
  }
  await page.setViewportSize({ width: 390, height: 900 });

  await openSetup(page);
  await frame(page, info, "ade-1123-setup-ru-390");
  await page.setViewportSize({ width: 1440, height: 900 });
  await expectSetupAligned(page);
  await expectDesktopTabs(page);
  await frame(page, info, "ade-1123-setup-resized-ru-1440");
});

test("ADE-1123 opens a held task on a desktop setup tab @webkit", async ({
  page,
}, info) => {
  info.annotations.push({
    type: "why-engines",
    description:
      "Compare the desktop tab labels with the setup tab resized from a phone.",
  });
  await scene(page, [start], "ru", 1440);
  await openSetup(page);
  await expectDesktopTabs(page);
  await frame(page, info, "ade-1123-setup-ru-1440");
});

async function expectDesktopTabs(page: Page) {
  const labels = page.locator(".project-tabs > .project-tab > span");
  await expect(labels.first()).toBeVisible();
  await expect(page.locator(".project-tabs-scroll-start")).toBeHidden();
  await expect(page.locator(".project-tabs-scroll-end")).toBeHidden();
  for (const label of await labels.all()) await expect(label).toBeVisible();
}

async function openSetup(page: Page) {
  await row(page)
    .getByRole("button", {
      name: ru.overview.waiting.openTerminal,
      exact: true,
    })
    .click();
  await expect(
    page.locator('.terminal-tab[aria-selected="true"]'),
  ).toContainText("Codex");
  await expect(
    page.getByText(ru.waiting.codexStarts.setup, { exact: true }),
  ).toBeVisible();
  const notice = page.locator(".codex-setup-notice");
  await expect(
    notice.getByText(ru.waiting.codexStarts.setupTask(taskTitle.ru), {
      exact: true,
    }),
  ).toBeVisible();
  await expect(notice.getByRole("button")).toHaveCount(2);
  await expect(
    notice.getByRole("button", {
      name: ru.waiting.codexStarts.decline,
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    notice.getByRole("button", { name: ru.terminal.role.cancel, exact: true }),
  ).toBeVisible();
  await expect(
    notice.getByText(
      ru.waiting.codexStarts.waiting(
        ru.waiting.codexStarts.taskTitle(taskTitle.ru),
      ),
      { exact: true },
    ),
  ).toHaveCount(0);
  await expectSetupAligned(page);
}

async function expectSetupAligned(page: Page) {
  const notice = page.locator(".codex-setup-notice");
  const instruction = notice.getByText(ru.waiting.codexStarts.setup, {
    exact: true,
  });
  const task = notice.getByText(
    ru.waiting.codexStarts.setupTask(taskTitle.ru),
    { exact: true },
  );
  await expect(instruction).toBeVisible();
  await expect(task).toBeVisible();
  expect(await task.evaluate((el) => el.getBoundingClientRect().left)).toBe(
    await instruction.evaluate((el) => el.getBoundingClientRect().left),
  );
}

test("declining and cancelling a Codex hook request affects only that held order @webkit", async ({
  page,
}, info) => {
  info.annotations.push({
    type: "why-engines",
    description: "Keyboard and pointer actions on the desktop waiting list.",
  });
  await scene(page, [start, another], "en", 1440);
  const labels = en.waiting.codexStarts;
  await expect(page.locator('[data-kind="codexStarts"] .count')).toHaveText(
    "2",
  );
  await row(page)
    .getByRole("button", { name: labels.decline, exact: true })
    .click();
  await expect(
    row(page).getByText(labels.declined, { exact: true }),
  ).toBeVisible();
  await expect(
    row(page).getByRole("button", { name: labels.proceed, exact: true }),
  ).toBeVisible();
  await expect(
    row(page, secondId).getByRole("button", {
      name: labels.proceed,
      exact: true,
    }),
  ).toHaveCount(0);
  await frame(page, info, "ade-1123-declined-en-1440");

  await row(page)
    .getByRole("button", { name: en.terminal.role.cancel, exact: true })
    .click();
  await expect(page.getByText(labels.cancelled, { exact: true })).toBeVisible();
  await expect(row(page)).toHaveCount(0);
  await expect(row(page, secondId)).toBeVisible();
  await expect(page.locator('[data-kind="codexStarts"] .count')).toHaveText(
    "1",
  );
});

test("a silent Codex proof offers both choices and a later proof clears the row @webkit", async ({
  page,
}, info) => {
  info.annotations.push({
    type: "why-engines",
    description:
      "The mobile notice and controls remain usable when the proof answers later.",
  });
  await scene(
    page,
    [
      {
        ...start,
        state: "checking",
        blocker: {
          code: "not_ready",
          details: { reason: "codex_hook_proof_unavailable" },
          message: "Codex proof unanswered",
          retryable: true,
          admitted: false,
        },
      },
    ],
    "ru",
    390,
  );
  const labels = ru.waiting.codexStarts;
  await expect(
    row(page).getByText(labels.silent, { exact: true }),
  ).toBeVisible();
  await expect(
    row(page).getByText(labels.proceedNote, { exact: true }),
  ).toBeVisible();
  await expect(
    row(page).getByRole("button", { name: labels.proceed, exact: true }),
  ).toBeVisible();
  await expect(
    row(page).getByRole("button", {
      name: ru.terminal.role.cancel,
      exact: true,
    }),
  ).toBeVisible();
  await frame(page, info, "ade-1123-proof-unanswered-ru-390");
  await page.evaluate((id) => {
    window.ADE_CODEX_SCENE.remove(id);
    document.dispatchEvent(new Event("visibilitychange"));
  }, startId);
  await expect(row(page)).toHaveCount(0, { timeout: 10_000 });
});

async function actions(page: Page) {
  return page.evaluate(() =>
    window.ADE_CODEX_SCENE.seen
      .filter(({ op }) => op === "agent.codex_task_start_action")
      .map(({ args }) => args),
  );
}

for (const language of ["en", "ru"] as const) {
  test(
    `starting without trusted hooks requires a fresh press and leads to the new payment terms (${language}) @webkit`,
    {
      annotation: [
        {
          type: "why-engines",
          description:
            "Repeated Enter must be suppressed on the focused start action.",
        },
        {
          type: "why-languages",
          description:
            "The PM approved the refusal and required the current terms beside Start in both languages.",
        },
      ],
    },
    async ({ page }, info) => {
      await scene(
        page,
        [{ ...start, state: "declined" }, another],
        language,
        390,
        {
          startTerms: true,
        },
      );
      const copy = language === "en" ? en : ru;
      const labels = copy.waiting.codexStarts;
      const held = row(page);
      const proceed = held.getByRole("button", {
        name: labels.proceed,
        exact: true,
      });

      await repeatEnterOn(page, proceed);
      expect(
        await actions(page),
        "a held Enter must not release the order",
      ).toEqual([]);
      await proceed.press("Enter");
      await expect
        .poll(() => actions(page))
        .toEqual([{ action: "proceed", start_id: startId }]);
      await expect(
        held.getByText(copy.terminal.role.state.starting, { exact: true }),
      ).toBeVisible();
      await frame(page, info, `ade-1123-release-checks-${language}-390`);

      await updateAccount(page, { ...account, overage: "possible" });
      await page.evaluate((id) => {
        window.ADE_CODEX_SCENE.refuseRelease(id);
        document.dispatchEvent(new Event("visibilitychange"));
      }, startId);
      await expect(
        held
          .getByRole("alert")
          .getByText(labels.paymentChanged, { exact: true }),
        "the original order shows why the start was refused",
      ).toBeVisible();
      await expect(
        held.getByText(labels.reorderPayment, { exact: true }),
      ).toBeVisible();
      await expect(held.getByText(labels.reorder, { exact: true })).toHaveCount(
        0,
      );
      await expect(proceed).toHaveCount(0);
      await expect(row(page, secondId).getByRole("alert")).toHaveCount(0);
      await frame(page, info, `ade-1123-payment-refused-${language}-390`);

      await held
        .getByRole("button", {
          name: copy.actions.mailView.openAgent,
          exact: true,
        })
        .click();
      await page.locator(`[data-opener="roster:${workerTerminal}"]`).click();
      const terminalsPane = page.locator(".project-panel-terminals");
      await expect(
        terminalsPane.locator(
          `[role="tab"][data-terminal="${workerTerminal}"]`,
        ),
      ).toHaveAttribute("aria-selected", "true");
      const startButton = terminalsPane
        .locator(".stopped-role")
        .getByRole("button", { name: copy.terminal.role.start, exact: true });
      const warning = copy.core.launchAccount.overagePossible(account.label);
      await expect(startButton).toBeVisible();
      await expect(
        startButton,
        "the next Start button describes the new payment terms",
      ).toHaveAccessibleDescription(
        new RegExp(warning.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "u"),
      );
      await expect(
        terminalsPane.getByText(warning, { exact: true }),
      ).toBeVisible();
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.start" || op === "agent.relaunch",
        ),
        "opening the role leaves the decision to Start with the person",
      ).toEqual([]);
      await frame(page, info, `ade-1123-new-payment-terms-${language}-390`);
    },
  );
}

test("a waiting Codex row stays under the pointer as an earlier order clears @webkit", async ({
  page,
}, info) => {
  info.annotations.push({
    type: "why-engines",
    description:
      "A real pointer press stays on the original button after a list update.",
  });
  await scene(page, [start, another], "en", 390);
  const cancel = row(page, secondId).getByRole("button", {
    name: en.terminal.role.cancel,
    exact: true,
  });
  await cancel.scrollIntoViewIfNeeded();
  const target = (await cancel.boundingBox())!;
  await page.mouse.move(
    target.x + target.width / 2,
    target.y + target.height / 2,
  );
  await page.mouse.down();
  try {
    await expect
      .poll(() =>
        cancel.evaluate((button) => {
          const box = button.getBoundingClientRect();
          return (
            box.width > 0 &&
            box.height > 0 &&
            button.matches(":active") &&
            button
              .getAnimations()
              .every(({ playState }) => playState === "finished")
          );
        }),
      )
      .toBe(true);
    const before = await cancel.boundingBox();
    expect(before).not.toBeNull();
    const read = await page.evaluate((id) => {
      const fixture = window.ADE_CODEX_SCENE;
      fixture.remove(id);
      document.dispatchEvent(new Event("visibilitychange"));
      return fixture.reads;
    }, startId);
    await expect
      .poll(() => page.evaluate(() => window.ADE_CODEX_SCENE.reads))
      .toBeGreaterThan(read);
    await expect(row(page)).toHaveCount(1);
    expect(
      await cancel.boundingBox(),
      "the pressed button must keep its position through the refresh",
    ).toEqual(before);
  } finally {
    await page.mouse.up();
  }
  await expect
    .poll(() => actions(page))
    .toEqual([{ action: "cancel", start_id: secondId }]);
  await expect(row(page)).toHaveCount(0);
  await expect(row(page, secondId)).toHaveCount(0);
  await frame(page, info, "ade-1123-cancelled-en-390");
});

test("a failed waiting Codex read can be retried from the list @webkit", async ({
  page,
}, info) => {
  info.annotations.push({
    type: "why-engines",
    description:
      "The read failure and retry button are visible at phone width.",
  });
  await scene(page, [start], "en", 390, { failFirstRead: true });
  const failure = page
    .getByRole("alert")
    .filter({ hasText: en.waiting.failed.codexStarts() });
  await expect(failure).toBeVisible();
  await frame(page, info, "ade-1123-read-failed-en-390");
  await failure
    .getByRole("button", { name: en.waiting.retry, exact: true })
    .click();
  await expect(failure).toHaveCount(0);
  await expect(row(page)).toBeVisible();
  await frame(page, info, "ade-1123-waiting-en-390");
});
