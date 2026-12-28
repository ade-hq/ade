// ADE-1066: the person answers an agent's own question while its letters would
// wait (docs/contracts/tasks.md 3.3): what stands beside the button, what the
// answer says of it to the core, and what the person reads once it is stored.
import { expect, test, type Page } from "@playwright/test";
import type { Common_LettersHeld } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  controlRequests,
  leadRole,
  publishTerminal,
  workerRole,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  everythingWaits,
  newProposal,
  newQuestion,
} from "./support/waiting-core";

const words = {
  ru: {
    silent:
      "Неизвестно, кто вошёл в аккаунт агента. Ход после ответа может быть платным.",
    payer:
      "Ответ сохранён. Агент получит его, когда вы нажмёте «Всё равно продолжить» на его вкладке.",
    waits:
      "Ответ сохранён. Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    choose: "Согласен",
    save: "Записать ответ",
    answer: "Ответить",
  },
  en: {
    silent:
      "It is not known who is signed in to the agent's account. The turn after your answer may cost money.",
    payer:
      "Your answer is saved. The agent gets it when you press “Go on anyway” on its tab.",
    waits:
      "Your answer is saved. Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    choose: "Согласен",
    save: "Record verdict",
    answer: "Answer",
  },
} as const;

const silence: Common_LettersHeld = {
  id: "payer_unanswered:1:7",
  since: ago(4),
};
const key: Common_LettersHeld = {
  id: "payer:1:1",
  since: ago(4),
  paid_elsewhere: { kind: "key" },
};

/** The two ways to answer an agent: its proposal, and its question. */
const ways = [
  ["proposal", newProposal, leadRole, "proposal.verdict"],
  ["question", newQuestion, workerRole, "mail.send"],
] as const;

type Way = (typeof ways)[number];
type Waits = NonNullable<
  ReturnType<typeof everythingWaits>["waiting"]["answerWaits"]
>;

async function open(
  page: Page,
  language: "ru" | "en",
  [way, id, role, op]: Way,
  before?: string,
  answerWaits?: Waits,
) {
  const text = words[language];
  await page.setViewportSize({ width: 390, height: 844 });
  const setup = everythingWaits();
  setup.waiting.answerWaits = answerWaits;
  const tab = setup.waiting.terminals.find(
    ({ agent }) => agent?.role_id === role,
  )!;
  // The agent waits for the answer, and nothing else waits for the agent.
  tab.payer_unanswered = before;
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto("/?section=overview");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const row = page.locator(`[data-waiting="${id}"]`);
  await row.getByRole("button").first().click();
  if (way === "proposal")
    await row.getByRole("button", { name: text.choose, exact: true }).click();
  else await row.getByRole("textbox").fill("14");
  const send = row.getByRole("button", {
    name: way === "proposal" ? text.save : text.answer,
    exact: true,
  });
  return {
    text,
    line: row.locator(".answer-held"),
    send,
    said: page.locator(".notice"),
    /** The client stops saying who is signed in. */
    silent: () =>
      publishTerminal(page, { ...tab, payer_unanswered: silence.id }),
    /** What the one answer said of the line. */
    async named() {
      await expect(row, "the answer went").toHaveCount(0);
      const sent = (await controlRequests(page)).filter(
        (request) => request.op === op,
      );
      expect(sent, "one answer").toHaveLength(1);
      return (sent[0]!.args as { held_shown?: string }).held_shown;
    },
  };
}

for (const language of ["ru", "en"] as const)
  for (const way of ways) {
    const tags = {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "each language has lines of its own",
      },
    };
    test(
      `the line stands beside the button and the answer names it, ${way[0]} ${language}`,
      tags,
      async ({ page }, info) => {
        const { text, line, send, named, said } = await open(
          page,
          language,
          way,
          silence.id,
        );
        await expect(line, "beside the button").toHaveText(text.silent);
        await expect(send).toHaveAccessibleDescription(text.silent);
        await send.scrollIntoViewIfNeeded();
        await expect(line, "both in sight").toBeInViewport({ ratio: 1 });
        await expect(send, "both in sight").toBeInViewport({ ratio: 1 });
        await shot(page, {
          animations: "disabled",
          path: info.outputPath(
            `persons-answer-line-${way[0]}-${language}-390.png`,
          ),
        });
        await send.click();
        expect(await named(), "the line that was read").toBe(silence.id);
        await expect(said.filter({ hasText: text.payer })).toHaveCount(0);
        await expect(said.filter({ hasText: text.waits })).toHaveCount(0);
      },
    );
    test(
      `an answer that waits for another payer says so, ${way[0]} ${language}`,
      tags,
      async ({ page }, info) => {
        const { text, line, send, named, said } = await open(
          page,
          language,
          way,
          undefined,
          { kept: "key", letters_held: key },
        );
        await expect(line, "no word of a silence").toHaveCount(0);
        await send.click();
        await expect(said, "what the person reads").toHaveText(text.payer);
        await shot(page, {
          animations: "disabled",
          path: info.outputPath(
            `persons-answer-payer-${way[0]}-${language}-390.png`,
          ),
        });
        expect(await named(), "no line was read").toBeUndefined();
      },
    );
    test(
      `a silence that begins under the press is not taken for read, ${way[0]} ${language}`,
      tags,
      async ({ page }, info) => {
        const { text, line, send, silent, named, said } = await open(
          page,
          language,
          way,
          undefined,
          { kept: "unknown", letters_held: silence },
        );
        await send.scrollIntoViewIfNeeded();
        await send.focus();
        // Space presses a button as it comes up, wherever the line has moved it.
        await page.keyboard.down("Space");
        await silent();
        await expect(line, "the scene: it came meanwhile").toBeVisible();
        await page.keyboard.up("Space");
        await expect(said, "what the person reads").toHaveText(text.waits);
        await shot(page, {
          animations: "disabled",
          path: info.outputPath(
            `persons-answer-waits-${way[0]}-${language}-390.png`,
          ),
        });
        expect(await named(), "no line was read").toBeUndefined();
      },
    );
  }
