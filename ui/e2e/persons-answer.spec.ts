// ADE-1066: the person answers an agent's own question while its letters would
// wait (docs/contracts/tasks.md 3.3): what stands beside the button, what the
// answer says of it to the core, and what the person reads once it is stored.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Common_LettersHeld } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  controlRequests,
  leadRole,
  publishTerminal,
  teamId,
  terminals,
  waitingCore,
  workerRole,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { cardTask, leadSilent, nobodyAnswers } from "./support/raised-core";
import {
  everythingWaits,
  newProposal,
  newQuestion,
  readyTask,
} from "./support/waiting-core";

const words = {
  ru: {
    silent:
      "Неизвестно, кто вошёл в аккаунт агента. Ход после ответа может быть платным.",
    payer:
      "Ответ сохранён. Агент получит его, когда вы нажмёте «Всё равно продолжить» на его вкладке.",
    waits:
      "Ответ сохранён. Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    given: "Ответ передан агенту.",
    rests:
      "Ответ сохранён. Агент прочитает его, когда вы ему напишете. Этот ход может быть платным.",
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
    given: "The agent has your answer.",
    rests:
      "Your answer is saved. The agent will read it when you write to it. That turn may cost money.",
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
  taskId: string | null = null,
) {
  const text = words[language];
  await page.setViewportSize({ width: 390, height: 844 });
  const setup = everythingWaits();
  setup.waiting.answerWaits = answerWaits;
  // Under the question's form then stands the button that opens its task.
  for (const mail of setup.waiting.questions)
    if (mail.id === id) mail.task_id = taskId;
  // The lead has no tab in the other scenes.
  if (role === leadRole) {
    const lead = structuredClone(terminals[0]!);
    lead.id = "01a254bc-f780-7041-8041-000000006600";
    lead.agent!.role_id = leadRole;
    setup.waiting.terminals.push(lead);
  }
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
  const names = (payer_unanswered: string | undefined) =>
    publishTerminal(page, { ...tab, payer_unanswered });
  return {
    text,
    row,
    line: row.locator(".answer-held"),
    send,
    said: page.locator(".notice"),
    /** The client stops saying who is signed in. */
    silent: () => names(silence.id),
    /** It says that the plan pays. */
    answers: () => names(undefined),
    /** How many answers have gone. */
    sent: async () =>
      (await controlRequests(page)).filter((request) => request.op === op)
        .length,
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
        const [stands, button] = [
          (await line.boundingBox())!,
          (await send.boundingBox())!,
        ];
        const gap =
          way[0] === "proposal"
            ? stands.y - (button.y + button.height)
            : button.y - (stands.y + stands.height);
        expect(gap, "no other thing between them").toBeGreaterThanOrEqual(0);
        if (way[0] === "proposal") expect(gap, "directly").toBeLessThan(24);
        await expect(send).toHaveAccessibleDescription(text.silent);
        await expect(line, "both in sight").toBeInViewport({ ratio: 1 });
        await expect(send, "both in sight").toBeInViewport({ ratio: 1 });
        await shot(page, {
          animations: "disabled",
          path: info.outputPath(
            `persons-answer-line-${way[0]}-${language}-390.png`,
          ),
        });
        // A press in its first half second would not count it as read.
        await page.waitForTimeout(600);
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
      `an agent that was only brought back reads it later, ${way[0]} ${language}`,
      tags,
      async ({ page }, info) => {
        const { text, send, said } = await open(
          page,
          language,
          way,
          undefined,
          { kept: "unknown" },
        );
        const take = (state: string) =>
          shot(page, {
            animations: "disabled",
            path: info.outputPath(
              `persons-answer-${state}-${way[0]}-${language}-390.png`,
            ),
          });
        await send.click();
        await expect(said, "what the person reads").toHaveText(text.rests);
        await take("rests");
        await waitingCore(page, "deliver", way[1]);
        await expect(said, "it has come").toHaveText(text.given);
        await take("given");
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

for (const way of ways)
  test(
    `a line that is not on the screen as a whole is not taken for read, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { text, line, send, named, said } = await open(
        page,
        "ru",
        way,
        silence.id,
        { kept: "unknown", letters_held: silence },
      );
      await expect(line, "the scene").toBeVisible();
      const at = (await line.boundingBox())!;
      if (way[0] === "proposal")
        // The lower edge of a smaller window goes through it, under the button.
        await page.setViewportSize({
          width: 390,
          height: Math.floor(at.y + at.height - 10),
        });
      else {
        // It is above the button, and goes under the head of the page.
        await page.setViewportSize({ width: 390, height: 420 });
        await line.evaluate((element) => {
          const head = document.querySelector(".app-header")!;
          const { bottom } = head.getBoundingClientRect();
          window.scrollBy(0, element.getBoundingClientRect().top - bottom + 10);
        });
      }
      const button = (await send.boundingBox())!;
      const { height } = page.viewportSize()!;
      expect(button.y, "the scene: the button").toBeGreaterThan(0);
      expect(button.y + button.height).toBeLessThanOrEqual(height);
      // Long enough for a line that is there.
      await page.waitForTimeout(800);
      await page.mouse.click(
        button.x + button.width / 2,
        button.y + button.height / 2,
      );
      expect(await named(), "a cut line counts").toBeUndefined();
      await expect(said, "what the person reads").toHaveText(text.waits);
    },
  );

for (const way of ways) {
  test(`a line whose right end is past the screen is not taken for read, ${way[0]}`, async ({
    page,
  }) => {
    const { line, send, named } = await open(page, "ru", way, silence.id);
    await expect(line, "the scene").toBeVisible();
    await line.evaluate((element) => {
      element.style.transform = "translateX(60px)";
    });
    const box = (await line.boundingBox())!;
    expect(box.x + box.width, "the scene: it is cut").toBeGreaterThan(395);
    await expect(send, "the scene: the button").toBeInViewport({ ratio: 1 });
    await page.waitForTimeout(800);
    await send.click();
    expect(await named(), "a cut line counts").toBeUndefined();
  });
  test(
    `a line of a page that is zoomed in counts only as a whole, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { line, send, named } = await open(page, "ru", way, silence.id);
      await expect(line, "the scene").toBeVisible();
      await line.evaluate((element) =>
        window.scrollBy(0, element.getBoundingClientRect().top - 200),
      );
      await send.evaluate((button) => button.focus({ preventScroll: true }));
      const zoom = await page.context().newCDPSession(page);
      await zoom.send("Emulation.setPageScaleFactor", { pageScaleFactor: 1.5 });
      const seen = () =>
        line.evaluate((element) => {
          const box = element.getBoundingClientRect();
          const screen = window.visualViewport!;
          return {
            zoom: screen.scale,
            high:
              box.top >= screen.offsetTop &&
              box.bottom <= screen.offsetTop + screen.height,
            starts: box.left >= screen.offsetLeft,
            ends: box.right <= screen.offsetLeft + screen.width,
          };
        });
      await expect
        .poll(seen, "the scene: only its right end is past the screen")
        .toEqual({ zoom: 1.5, high: true, starts: true, ends: false });
      await page.waitForTimeout(800);
      await page.keyboard.press("Enter");
      expect(await named(), "a cut line counts").toBeUndefined();
    },
  );
}

for (const way of ways)
  test(`a line with a strip over its middle is not taken for read, ${way[0]}`, async ({
    page,
  }) => {
    const { line, send, named } = await open(page, "ru", way, silence.id);
    await expect(line, "the scene").toBeInViewport({ ratio: 1 });
    await expect(send, "the scene: the button").toBeInViewport({ ratio: 1 });
    const free = await line.evaluate((element) => {
      const box = element.getBoundingClientRect();
      const strip = document.createElement("div");
      strip.style.cssText = `position: fixed; left: 0; right: 0; height: 12px;
        top: ${box.top + box.height / 2 - 6}px; z-index: 9999; background: gray`;
      document.body.append(strip);
      const at = (y: number) =>
        element.contains(
          document.elementFromPoint(box.left + box.width / 2, y),
        );
      return [
        at(box.top + 2),
        at(box.top + box.height / 2),
        at(box.bottom - 2),
      ];
    });
    expect(free, "the scene: only the middle is covered").toEqual([
      true,
      false,
      true,
    ]);
    await page.waitForTimeout(800);
    await send.click();
    expect(await named(), "a covered line counts").toBeUndefined();
  });

test("a press that was dropped leaves nothing to a shortcut of the field", async ({
  page,
}) => {
  const { line, row, send, named } = await open(
    page,
    "ru",
    ways[1],
    silence.id,
  );
  await expect(line, "the scene").toBeInViewport({ ratio: 1 });
  await page.waitForTimeout(800);
  const box = (await send.boundingBox())!;
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x, y + box.height + 40);
  await page.mouse.up();
  await expect(row, "the scene: nothing went").toHaveCount(1);
  // Now the line goes under the head of the page, and the field stays in sight.
  await page.setViewportSize({ width: 390, height: 420 });
  const under = () =>
    line.evaluate((element) => {
      const head = document.querySelector(".app-header")!;
      return (
        head.getBoundingClientRect().bottom -
        element.getBoundingClientRect().top
      );
    });
  await page.evaluate((by) => window.scrollBy(0, by), 10 - (await under()));
  const field = row.getByRole("textbox");
  await field.evaluate((element) => element.focus({ preventScroll: true }));
  expect(await under(), "the scene: a part is covered").toBeGreaterThan(5);
  await page.keyboard.press("Control+Enter");
  expect(await named(), "the line of the dropped press").toBeUndefined();
});

test("a line that ends at the edge of the screen after the choice is read", async ({
  page,
}) => {
  const { text, row, line, send, named } = await open(
    page,
    "ru",
    ways[0],
    silence.id,
  );
  await expect(line, "the scene").toBeVisible();
  const bottom = async () => {
    const box = (await line.boundingBox())!;
    return box.y + box.height;
  };
  const height = Math.floor(await bottom()) - 10;
  await page.setViewportSize({ width: 390, height });
  expect(await bottom(), "the scene: it is cut").toBeGreaterThan(height + 5);
  await row.getByRole("button", { name: text.choose, exact: true }).click();
  // The page has scrolled just so far, and a phone's bar has room below.
  const gap = await page.evaluate(
    () =>
      16 *
      Number.parseFloat(
        getComputedStyle(document.documentElement).getPropertyValue(
          "--space-4",
        ),
      ),
  );
  expect(gap, "the scene").toBeGreaterThan(8);
  await expect
    .poll(
      async () => Math.abs(height - (await bottom()) - gap),
      "the usual gap below",
    )
    .toBeLessThanOrEqual(1);
  // Now the screen ends where the line does, or a part of a pixel before.
  await page.setViewportSize({
    width: 390,
    height: Math.floor(await bottom()),
  });
  expect(
    Math.abs((await bottom()) - page.viewportSize()!.height),
    "at the edge",
  ).toBeLessThanOrEqual(1);
  await page.waitForTimeout(800);
  const button = (await send.boundingBox())!;
  await page.mouse.click(
    button.x + button.width / 2,
    button.y + button.height / 2,
  );
  expect(await named(), "a whole line at the edge").toBe(silence.id);
});

test("what the person types stays in sight over a phone's keyboard", async ({
  page,
}) => {
  const { text, row, line, send, named, said } = await open(
    page,
    "ru",
    ways[1],
    silence.id,
    { kept: "unknown", letters_held: silence },
  );
  // What the keyboard leaves of the page.
  await page.setViewportSize({ width: 390, height: 420 });
  const field = row.getByRole("textbox");
  /** The lines here are short, so none of them is broken. */
  const typedInSight = (what: string) =>
    expect
      .poll(
        () =>
          field.evaluate((element) => {
            const area = element as HTMLTextAreaElement;
            const style = getComputedStyle(area);
            const high =
              Number.parseFloat(style.lineHeight) ||
              Number.parseFloat(style.fontSize) * 1.2;
            const before = area.value.slice(0, area.selectionStart);
            const top =
              area.getBoundingClientRect().top +
              Number.parseFloat(style.borderTopWidth) +
              Number.parseFloat(style.paddingTop) +
              (before.split("\n").length - 1) * high -
              area.scrollTop;
            const head = document
              .querySelector(".app-header")!
              .getBoundingClientRect().bottom;
            // Within a pixel or two, as the browser scrolls inside the field.
            return top >= head - 2 && top + high <= innerHeight + 2;
          }),
        `the typed line is in sight, ${what}`,
      )
      .toBe(true);
  await field.fill("");
  for (const [n, words] of ["Да", "такой", "размер", "берём"].entries()) {
    if (n) await field.press("Enter");
    for (const letter of words) {
      await field.pressSequentially(letter);
      await typedInSight(`line ${n + 1}`);
    }
  }
  await expect(field).toHaveValue("Да\nтакой\nразмер\nберём");
  await expect(line, "they fit").toBeInViewport({ ratio: 1 });
  await expect(send, "they fit").toBeInViewport({ ratio: 1 });

  // The person draws the field taller than what is left of the page.
  await field.evaluate((element) => (element.style.height = "440px"));
  await field.press("Control+Home");
  for (const letter of "Ну ") {
    await field.pressSequentially(letter);
    await typedInSight("in a tall field");
  }
  await page.waitForTimeout(600);
  await send.click();
  expect(await named(), "the line was not in sight").toBeUndefined();
  await expect(said, "what the person reads").toHaveText(text.waits);
});

/** When the line came and when the pointer went down, by the page's own clock. */
async function watches(page: Page) {
  await page.evaluate(() => {
    const seen = window as unknown as { came?: number; down?: number };
    new MutationObserver(() => {
      if (document.querySelector(".answer-held:not([data-gone])"))
        seen.came ??= performance.now();
    }).observe(document.body, { childList: true, subtree: true });
    for (const down of ["pointerdown", "keydown"])
      window.addEventListener(
        down,
        () => (seen.down = performance.now()),
        true,
      );
  });
  return () =>
    page.evaluate(() => {
      const seen = window as unknown as { came: number; down: number };
      return seen.down - seen.came;
    });
}

for (const way of ways) {
  const aimed = async (page: Page, send: Locator) => {
    await send.scrollIntoViewIfNeeded();
    const box = (await send.boundingBox())!;
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    await page.mouse.move(x, y);
    return {
      box,
      async press() {
        await page.mouse.down();
        await page.mouse.up();
      },
    };
  };
  test(
    `the line comes under a finger that aims at the button, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { line, send, row, silent, sent, named } = await open(
        page,
        "ru",
        way,
        undefined,
        undefined,
        readyTask,
      );
      const { box, press } = await aimed(page, send);
      const between = await watches(page);
      const rows = page.locator('[data-waiting] [aria-expanded="true"]');
      const [opened, address] = [await rows.count(), page.url()];
      await silent();
      await expect(line, "the scene").toBeVisible();
      if (way[0] === "proposal") {
        expect(await send.boundingBox(), "the button stays").toEqual(box);
        await press();
        const read = (await between()) >= 500 ? silence.id : undefined;
        expect(await named(), "only what had stood there").toBe(read);
        return;
      }
      // The button has gone down, and only the line itself is at its old place.
      await press();
      await page.waitForTimeout(300);
      expect(await sent(), "an answer went from beside the button").toBe(0);
      expect(await rows.count(), "something opened").toBe(opened);
      expect(page.url(), "another page opened").toBe(address);
      await expect(row.getByRole("textbox"), "what was typed").toHaveValue(
        "14",
      );
    },
  );
  test(
    `the line goes under a finger that aims at the button, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { line, send, answers, named } = await open(
        page,
        "ru",
        way,
        silence.id,
        undefined,
        readyTask,
      );
      await expect(line, "the scene").toBeVisible();
      const { box, press } = await aimed(page, send);
      await answers();
      await expect(line, "the scene").toBeHidden();
      expect(await send.boundingBox(), "the button stays").toEqual(box);
      await expect(send, "it describes nothing").toHaveAccessibleDescription(
        "",
      );
      await press();
      expect(await named(), "a line that is gone").toBeUndefined();
    },
  );
}

for (const way of ways) {
  const keys =
    way[0] === "proposal" ? ["Enter", "Space"] : ["Enter", "Space", "field"];
  for (const by of keys)
    test(
      `a key pressed as the line comes names none that was not read, ${way[0]} ${by}`,
      { tag: "@chromium" },
      async ({ page }) => {
        const { line, send, row, silent, named } = await open(page, "en", way);
        const between = await watches(page);
        const from = by === "field" ? row.getByRole("textbox") : send;
        await from.focus();
        // A line below the edge of the screen would not count anyway.
        await send.evaluate((button) =>
          button.scrollIntoView({ block: "center" }),
        );
        await silent();
        await expect(line, "the scene").toBeInViewport({ ratio: 1 });
        await from.press(by === "field" ? "Control+Enter" : by);
        const read = (await between()) >= 500 ? silence.id : undefined;
        expect(await named(), "only what had stood there").toBe(read);
      },
    );
  test(
    `the words follow the answer to the agent, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { text, send, said } = await open(page, "ru", way, undefined, {
        kept: "key",
        letters_held: key,
      });
      await send.click();
      await expect(said, "the scene").toHaveText(text.payer);
      await waitingCore(page, "deliver", way[1]);
      await expect(said, "it has come").toHaveText(text.given);
      await expect(said, "for a moment").toHaveCount(0);
    },
  );
  test(
    `an answer that came before the reply never waits, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { text, send, said } = await open(page, "ru", way, undefined, {
        kept: "key",
        letters_held: key,
        given: true,
      });
      // Also words that stood there for a moment only.
      await page.evaluate(() => {
        const seen: string[] = [];
        Object.assign(window, { SAID: seen });
        new MutationObserver(() => {
          const now = document.querySelector(".notice")?.textContent;
          if (now) seen.push(now);
        }).observe(document.body, {
          childList: true,
          subtree: true,
          characterData: true,
        });
      });
      await send.click();
      await expect(said, "it has come").toHaveText(text.given);
      const seen = await page.evaluate(
        () => (window as unknown as { SAID: string[] }).SAID,
      );
      expect([...new Set(seen)], "what was said").toEqual([text.given]);
    },
  );
  test(
    `another page tells it too, and the page opened again says nothing old, ${way[0]}`,
    { tag: "@chromium" },
    async ({ page }) => {
      const { text, send, said } = await open(page, "ru", way, undefined, {
        kept: "key",
        letters_held: key,
      });
      // The rail is a drawer at the phone's width.
      await page.setViewportSize({ width: 1200, height: 844 });
      const link = (href: string) =>
        page.locator(`.sections .section-link[href*="${href}"]`);
      await send.click();
      await expect(said, "the scene").toHaveText(text.payer);
      await link("settings").click();
      await expect(link("settings")).toHaveAttribute("aria-current", "page");
      await expect(said, "it still waits").toHaveText(text.payer);
      await waitingCore(page, "deliver", way[1]);
      await expect(said, "there as well").toHaveText(text.given);
      await link("overview").click();
      await expect(link("overview")).toHaveAttribute("aria-current", "page");
      await expect(page.locator(".waiting-kind").first()).toBeVisible();
      await expect(said.filter({ hasText: text.payer })).toHaveCount(0);
      await expect(said).toHaveCount(0);
      await expect(page.getByText(text.payer)).toHaveCount(0);
    },
  );
}

test(
  "a proposal that is answered opens again once the core has replied",
  { tag: "@chromium" },
  async ({ page }) => {
    const setup = everythingWaits();
    setup.waiting.answerWaits = {
      kept: "key",
      letters_held: key,
      late: true,
    };
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...setup,
      decisions: [],
    });
    await page.goto(`/?project=${teamId}&tab=agents&team=proposals`);
    const card = page
      .locator(".owner-page-card")
      .filter({ hasText: "Новый экран оплаты" });
    const button = (name: string) =>
      card.getByRole("button", { name, exact: true });
    await button(words.ru.choose).click();
    await card.getByRole("textbox").fill("Да, такой.");
    await button(words.ru.save).click();
    // It is in the other list by now, and the reply is still to come.
    const answered = page.locator("section:has(> h2)", {
      hasText: "Отвеченные предложения",
    });
    await expect(answered.locator(".owner-page-card")).toHaveCount(1);
    await expect(button("Сохранение…"), "it is on its way").toBeDisabled();
    const stale = card.getByRole("status");
    await expect(stale, "nothing else has changed the round").toHaveCount(0);

    await waitingCore(page, "release");
    await button("Открыть раунд").click();
    await expect(card.getByRole("textbox"), "what was sent").toHaveValue("");
    await expect(stale, "nothing else has changed the round").toHaveCount(0);
    await expect(page.locator(".notice")).toHaveText(words.ru.payer);
  },
);

/** Three pages have the field of a question, and the task's page one for notes. */
async function openCard(page: Page) {
  const setup = nobodyAnswers();
  setup.waiting.answerWaits = { kept: "key", letters_held: key, late: true };
  setup.waiting.tasks.find(({ id }) => id === cardTask)!.holder = {
    holder: { kind: "role", role_id: workerRole },
    assignment_id: "01a254bc-f780-7030-8030-000000001066",
    purpose: "work",
  };
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await page.setViewportSize({ width: 1440, height: 900 });
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(`/?project=${teamId}`);
  return {
    asked: page.locator(`.ov-waiting [data-question="${leadSilent}"]`),
    row: page.locator(`[data-waiting="${leadSilent}"]`),
    async toOverview() {
      await page
        .locator(".sections .section-link", { hasText: "Обзор" })
        .click();
      await expect(page.locator(".waiting-page")).toBeVisible();
    },
    toTask: (from: Locator) =>
      from.getByRole("button", { name: "Открыть задачу PAY-12" }).click(),
  };
}

test(
  "the person's own answer on its way closes the question for nobody else",
  { tag: "@chromium" },
  async ({ page }) => {
    const { asked, row, toOverview, toTask } = await openCard(page);
    const closed = "Вопрос уже закрыт. Ваш текст ещё не отправлен.";
    const count = page.locator(".sections .section-count [aria-hidden]");
    await asked.getByRole("button").first().click();
    await asked.getByRole("textbox").fill("Да.");
    const before = Number(await count.first().textContent());
    await asked
      .getByRole("button", { name: words.ru.answer, exact: true })
      .click();
    await expect(count.first(), "the scene: it left the list").toHaveText(
      String(before - 1),
    );
    const waits = async (place: Locator, where: string) => {
      await expect(place.getByRole("textbox"), where).toHaveValue("Да.");
      await expect(place, `closed ${where}`).not.toContainText(closed);
      await expect(
        place.getByRole("button", { name: words.ru.answer, exact: true }),
        `the button ${where}`,
      ).toBeDisabled();
    };
    await waits(asked, "in the project");
    await toOverview();
    await row.getByRole("button").first().click();
    await waits(row, "in the overview");
    await toTask(row);
    const message = page.locator(`[data-message="${leadSilent}"]`);
    await waits(message, "on the task's page");

    await waitingCore(page, "release");
    await expect(page.locator(".notice")).toHaveText(words.ru.payer);
    await expect(message.getByRole("textbox")).toHaveCount(0);
  },
);

test(
  "a note to an agent takes from the field only what was sent",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row, toOverview, toTask } = await openCard(page);
    await toOverview();
    await row.getByRole("button").first().click();
    await toTask(row);
    const form = page.locator("form.composer:not(.answer-form)");
    const field = form.getByRole("textbox");
    const send = form.getByRole("button", { name: "Отправить", exact: true });
    const said = page.locator(".notice");
    const sent = async () =>
      (await controlRequests(page))
        .filter(({ op }) => op === "mail.send")
        .map(({ args }) => args.text);

    await field.fill("Первое.");
    await send.click();
    await expect.poll(sent).toEqual(["Первое."]);
    await expect(send, "it is on its way").toBeDisabled();
    await field.fill("Второе.");
    await waitingCore(page, "release");
    await expect(said, "it went").toBeVisible();
    await expect(field, "typed since then").toHaveValue("Второе.");

    await expect(send).toBeEnabled();
    await send.click();
    await expect.poll(sent).toEqual(["Первое.", "Второе."]);
    await waitingCore(page, "release");
    await expect(field, "what was sent").toHaveValue("");
  },
);
