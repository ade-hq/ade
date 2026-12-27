// ADE-1066: the payer of an agent's work changed while it worked. Its tab says why letters and
// events wait, and offers to go on anyway and to stop the agent.
import { expect, test, type Page } from "@playwright/test";
import type {
  Common_LettersHeld,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  controlRequests,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

const words = {
  ru: {
    goOn: "Всё равно продолжить",
    stop: "Остановить",
    key: "Claude Code сообщает о ключе API: работа может оплачиваться по нему, а не по подписке. Письма и события для агента ждут.",
    token:
      "Подписка не подтверждена: программа вошла по токену, и adehq не видит, кто за него платит. Письма и события для агента ждут.",
    silent:
      "Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    failed: "Не получилось, нажмите ещё раз.",
  },
  en: {
    goOn: "Go on anyway",
    stop: "Stop",
    key: "Claude Code reports an API key: work may be billed to it, not to the subscription. Letters and events for the agent are waiting.",
    token:
      "The subscription is not confirmed: the program signed in with a token, and adehq cannot see who pays for it. Letters and events for the agent are waiting.",
    silent:
      "Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    failed: "That did not work, press again.",
  },
} as const;

const held = {
  key: { id: "payer:1:1", since: ago(4), paid_elsewhere: { kind: "key" } },
  token: { id: "payer:1:1", since: ago(4), paid_elsewhere: { kind: "way" } },
  silent: { id: "payer_unanswered:1:7", since: ago(4) },
} as const satisfies Record<string, Common_LettersHeld>;

async function open(
  page: Page,
  letters_held: Common_LettersHeld,
  [language, width]: readonly ["ru" | "en", number],
  lettersHeld: true | "refuses" = true,
) {
  await page.setViewportSize({ width, height: 844 });
  const source = terminals.find(({ id }) => id === workerTerminal)!;
  const tab: Common_Terminal = { ...source, letters_held };
  const setup = nothingWaits();
  setup.waiting.terminals = [tab];
  await page.addInitScript(
    (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
    language,
  );
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
    lettersHeld,
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const line = page.locator("[data-letters-held]");
  const button = (name: string) =>
    line.getByRole("button", { name, exact: true });
  return { line, button };
}

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  for (const kind of ["key", "token", "silent"] as const) {
    test(
      `the line offers to go on and to stop, ${kind} ${language}`,
      {
        tag: "@chromium",
        annotation: {
          type: "why-languages",
          description: "each language has lines and buttons of its own",
        },
      },
      async ({ page }, info) => {
        const { line, button } = await open(page, held[kind], [language, 390]);
        await expect(line.locator("p")).toHaveText(text[kind]);
        await expect(
          button(text.stop),
          "the stop button on the line",
        ).toBeVisible();
        await expect(button(text.goOn)).toBeVisible();
        for (const width of [390, 1200]) {
          await page.setViewportSize({ width, height: 844 });
          await expect(button(text.goOn)).toBeVisible();
          await shot(page, {
            path: info.outputPath(
              `letters-held-${kind}-${language}-${String(width)}.png`,
            ),
          });
        }
        await button(text.goOn).click();
        await expect(line).toHaveCount(0);
        expect(await controlRequests(page)).toContainEqual({
          op: "agent.go_on",
          args: { terminal_id: workerTerminal, id: held[kind].id },
        });
      },
    );
  }
}

test(
  "the stop button of the line stops this agent",
  { tag: "@chromium" },
  async ({ page }) => {
    const { line, button } = await open(page, held.key, ["ru", 1280]);
    await button(words.ru.stop).click();
    // It asks first, as the tab's own stop does, since the agent runs.
    await page.locator(".role-tab-header .core-confirm .danger").click();
    await expect
      .poll(async () => (await controlRequests(page)).map(({ op }) => op))
      .toContain("agent.stop");
    await expect(line).toBeVisible();
  },
);

test(
  "a refused press leaves the line and says that it did not work",
  { tag: "@chromium" },
  async ({ page }) => {
    const { line, button } = await open(page, held.key, ["ru", 390], "refuses");
    await button(words.ru.goOn).click();
    await expect(line.locator("p")).toContainText(words.ru.failed);
    await expect(button(words.ru.goOn)).toBeEnabled();
  },
);
