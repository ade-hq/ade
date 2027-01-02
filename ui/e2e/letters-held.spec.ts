// ADE-1066: the payer of an agent's work changed while it worked. Its tab says why letters and
// events wait, and offers to go on anyway and to stop the agent.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_LettersHeld,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  publishTerminal,
  roles,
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
    settings:
      "В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке. Письма и события для агента ждут.",
    token:
      "Подписка не подтверждена: программа вошла по токену, и adehq не видит, кто за него платит. Письма и события для агента ждут.",
    silent:
      "Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    nobody:
      "В аккаунт Claude Code никто не вошёл. Письма и события для агента ждут, пока вы не войдёте.",
    expired:
      "Вход в аккаунт Claude Code истёк. Письма и события для агента ждут, пока вы не войдёте.",
    signIn: "Войти в аккаунт",
    command:
      "Фоновая команда агента ещё идёт, после неё он может продолжить сам.",
    card: "работа может идти не по подписке",
    work: "Фоновая работа агента ещё идёт, после неё он может продолжить сам.",
    failed: "Не получилось, нажмите ещё раз.",
  },
  en: {
    goOn: "Go on anyway",
    stop: "Stop",
    key: "Claude Code reports an API key: work may be billed to it, not to the subscription. Letters and events for the agent are waiting.",
    settings:
      "The settings name an API key: work may be billed to it, not to the subscription. Letters and events for the agent are waiting.",
    token:
      "The subscription is not confirmed: the program signed in with a token, and adehq cannot see who pays for it. Letters and events for the agent are waiting.",
    silent:
      "Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    nobody:
      "Nobody is signed in to the Claude Code account. Letters and events for the agent wait until you sign in.",
    expired:
      "The sign-in to the Claude Code account has expired. Letters and events for the agent wait until you sign in.",
    signIn: "Sign in",
    command:
      "The agent's background command is still running; it may go on by itself after it.",
    card: "work may not be on the subscription",
    work: "The agent's background work is still running; it may go on by itself after it.",
    failed: "That did not work, press again.",
  },
} as const;

const held = {
  key: { id: "payer:1:1", since: ago(4), paid_elsewhere: { kind: "key" } },
  settings: {
    id: "payer:1:1",
    since: ago(4),
    paid_elsewhere: { kind: "key", path: "/home/me/.claude/settings.json" },
  },
  token: { id: "payer:1:1", since: ago(4), paid_elsewhere: { kind: "way" } },
  silent: { id: "payer_unanswered:1:7", since: ago(4) },
  nobody: {
    id: "payer_unanswered:1:7:nobody",
    since: ago(4),
    signed_out: "nobody",
  },
  expired: {
    id: "payer_unanswered:1:7:expired",
    since: ago(4),
    signed_out: "expired",
  },
} as const satisfies Record<string, Common_LettersHeld>;

async function open(
  page: Page,
  letters_held: Common_LettersHeld,
  [language, width]: readonly ["ru" | "en", number],
  lettersHeld: true | "refuses" | "late" = true,
  account = accounts[0]!,
) {
  await page.setViewportSize({ width, height: 844 });
  const source = terminals.find(({ id }) => id === workerTerminal)!;
  // It has worked and rests now, so nothing but the payer keeps the letters.
  const agent = source.agent!;
  const tab: Common_Terminal = {
    ...source,
    accounts: [
      {
        client: "claude_code",
        account_id: account.id,
        resolved_by: "role",
      },
    ],
    letters_held,
    agent: {
      ...agent,
      state: "waiting_input",
      state_since: ago(5),
      idle_confirmed_at: ago(5),
      session: { ...agent.session, verification: "verified" },
    },
  };
  /** Another payer takes the place of the one that is shown. */
  const changes = () =>
    publishTerminal(page, {
      ...tab,
      letters_held: { ...held.token, id: "payer:1:2" },
    });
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
    roles: roles.map((role) =>
      role.terminal_id === workerTerminal
        ? {
            ...role,
            state: "waiting_input",
            control: { ...role.control!, launch: null },
          }
        : role,
    ),
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const line = page.locator("[data-letters-held]");
  const button = (name: string) =>
    line.getByRole("button", { name, exact: true });
  const lifts = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "agent.go_on");
  return { line, button, changes, lifts, tab };
}

/** The whole line with its buttons is in the picture. */
async function inSight(line: Locator, buttons: Locator[]) {
  await line.evaluate((shown) => shown.scrollIntoView({ block: "center" }));
  for (const each of buttons) await expect(each).toBeInViewport({ ratio: 1 });
}

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  test(
    `the line says that the agent may go on after its own work, ${language}`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "each language has a sentence of its own",
      },
    },
    async ({ page }, info) => {
      const { line, button, tab } = await open(page, held.key, [language, 390]);
      const said = line.locator("p");
      await expect(said, "without a command").toHaveText(text.key);
      const background = { kind: "command", since: ago(3) } as const;
      await publishTerminal(page, {
        ...tab,
        letters_held: held.silent,
        background,
      });
      await expect(said, "silence with a command").toHaveText(text.silent);
      await publishTerminal(page, {
        ...tab,
        letters_held: held.key,
        background: { ...background, kind: "unknown" },
      });
      await expect(said, "other work of its own").toHaveText(
        `${text.key} ${text.work}`,
      );
      for (const kind of ["key", "token", "settings"] as const) {
        await publishTerminal(page, {
          ...tab,
          letters_held: held[kind],
          // The core never sends the one without the other.
          waits: { ...held[kind], reason: "payer_changed" },
          background,
        });
        await expect(said, `${kind} with a command`).toHaveText(
          `${text[kind]} ${text.command}`,
        );
      }
      for (const width of [390, 1200]) {
        await page.setViewportSize({ width, height: 844 });
        await inSight(line, [button(text.goOn), button(text.stop)]);
        await shot(page, {
          // What the wider window shows anew fades in.
          animations: "disabled",
          path: info.outputPath(
            `letters-held-command-${language}-${String(width)}.png`,
          ),
        });
      }
      const card = page.locator(
        `.project-item[data-project-id="${teamId}"] .project-item-line`,
      );
      await expect(card, "the project's card").toContainText(text.card);
    },
  );
  for (const kind of ["nobody", "expired"] as const) {
    test(
      `the line leads to the sign-in of the account, ${kind} ${language}`,
      {
        tag: "@chromium",
        annotation: {
          type: "why-languages",
          description: "each language has lines and buttons of its own",
        },
      },
      async ({ page }, info) => {
        // Not the first of its program, nor the one that new agents get.
        const account = accounts[1]!;
        expect(
          accounts.filter(({ client }) => client === account.client).length,
          "the scene: other accounts of the same program",
        ).toBeGreaterThan(1);
        const { line, button } = await open(
          page,
          held[kind],
          [language, 390],
          true,
          account,
        );
        await expect(line.locator("p")).toHaveText(text[kind]);
        const buttons = [text.signIn, text.stop].map(button);
        for (const each of buttons) await expect(each).toBeVisible();
        await expect(
          button(text.goOn),
          "a turn without a sign-in would fail",
        ).toHaveCount(0);
        await inSight(line, buttons);
        await shot(page, {
          animations: "disabled",
          path: info.outputPath(`letters-held-${kind}-${language}-390.png`),
        });
        await button(text.signIn).click();
        const row = page.locator(`#account-${account.id}`);
        await expect(row, "the account in the settings").toBeFocused();
        await expect(row, "in sight").toBeInViewport();
      },
    );
  }
  for (const kind of ["nobody", "expired"] as const) {
    test(
      `the line still leads to the sign-in after the client has said nothing, ${kind} ${language}`,
      {
        tag: "@chromium",
        annotation: {
          type: "why-languages",
          description: "each language has lines and buttons of its own",
        },
      },
      async ({ page }) => {
        const account = accounts[1]!;
        const { line, button, tab } = await open(
          page,
          held[kind],
          [language, 390],
          true,
          account,
        );
        await expect(button(text.signIn), "the scene").toBeVisible();
        // The core goes on saying it through a silence. After a long one it counts anew.
        const later = {
          ...held[kind],
          id: `payer_unanswered:1:9:${kind}`,
          since: ago(1),
        };
        await publishTerminal(page, { ...tab, letters_held: later });
        await expect(line, "the scene: the later line").toHaveAttribute(
          "data-letters-held",
          later.id,
        );
        await expect(line.locator("p")).toHaveText(text[kind]);
        await expect(
          button(text.signIn),
          "the way to the sign-in after the silence",
        ).toBeVisible();
        await expect(button(text.goOn)).toHaveCount(0);
        await button(text.signIn).click();
        await expect(
          page.locator(`#account-${account.id}`),
          "the account in the settings",
        ).toBeFocused();
      },
    );
  }
  for (const kind of ["key", "settings", "token", "silent"] as const) {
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
          await inSight(line, [button(text.goOn), button(text.stop)]);
          await shot(page, {
            // What the wider window shows anew fades in.
            animations: "disabled",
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
  "an agent at rest waits for the decision in yellow, and is not called free",
  { tag: "@chromium" },
  async ({ page }) => {
    const { line, tab } = await open(page, held.silent, ["ru", 1280]);
    const chip = page.locator(".role-tab-header .role-tab-state:visible");
    const works: Common_Terminal["agent"] = {
      ...tab.agent!,
      state: "running",
      idle_confirmed_at: null,
    };
    for (const [name, terminal, word, tone] of [
      ["silence", tab, "Свободен", "--accent-text"],
      ["a key", { ...tab, letters_held: held.key }, "Ждёт", "--warn"],
      ["settings", { ...tab, letters_held: held.settings }, "Ждёт", "--warn"],
      ["a token", { ...tab, letters_held: held.token }, "Ждёт", "--warn"],
      [
        "at work with a key",
        { ...tab, letters_held: held.key, agent: works },
        "Работает",
        "--ok",
      ],
    ] as const) {
      await publishTerminal(page, terminal);
      await expect(line, name).toHaveCount(1);
      await expect(chip.first(), `the state with ${name}`).toHaveText(word);
      const color = await page.evaluate((variable) => {
        const sample = document.body.appendChild(document.createElement("i"));
        sample.style.color = `var(${variable})`;
        const shown = getComputedStyle(sample).color;
        sample.remove();
        return shown;
      }, tone);
      await expect(chip.first(), `the colour with ${name}`).toHaveCSS(
        "color",
        color,
      );
    }
  },
);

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

test(
  "another key during a press does not make it one for the next payer",
  { tag: "@chromium" },
  async ({ page }) => {
    const { line, button, changes, lifts } = await open(page, held.key, [
      "ru",
      1280,
    ]);
    const goOn = button(words.ru.goOn);
    await goOn.focus();
    await goOn.hover();
    await page.mouse.down();
    await changes();
    await expect(line).toHaveAttribute("data-letters-held", "payer:1:2");
    await page.keyboard.press("Shift");
    await goOn.hover();
    await page.mouse.up();
    expect(await lifts(), "a press for another payer").toHaveLength(0);

    await goOn.click();
    await expect
      .poll(async () => (await lifts()).at(-1)?.args.id)
      .toBe("payer:1:2");
  },
);

test(
  "a late refusal of the last press leaves the next one as it is",
  { tag: "@chromium" },
  async ({ page }) => {
    const { line, button, changes, lifts, tab } = await open(
      page,
      held.key,
      ["ru", 1280],
      "late",
    );
    const goOn = button(words.ru.goOn);
    await goOn.click();
    await changes();
    await expect(line).toHaveAttribute("data-letters-held", "payer:1:2");
    await goOn.click();
    await expect.poll(async () => (await lifts()).length).toBe(2);
    // It comes after the refusal on the same connection.
    await publishTerminal(page, {
      ...tab,
      letters_held: { ...held.token, id: "payer:1:2" },
      background: { kind: "command", since: ago(3) },
    });
    await expect(line.locator("p")).toHaveText(
      `${words.ru.token} ${words.ru.command}`,
    );
    await expect(goOn, "the press that is on its way").toHaveAttribute(
      "aria-disabled",
      "true",
    );
  },
);

for (const key of ["Enter", "Space"] as const) {
  test(
    `a held ${key} that began at one payer says nothing about the next`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-both",
        description: "Enter presses again while it is held, Space at its end",
      },
    },
    async ({ page }) => {
      const { line, button, changes, lifts } = await open(
        page,
        held.key,
        ["ru", 1280],
        "refuses",
      );
      const goOn = button(words.ru.goOn);
      await goOn.focus();
      await page.keyboard.down(key);
      if (key === "Enter")
        await expect(line.locator("p")).toContainText(words.ru.failed);
      await changes();
      await expect(line).toHaveAttribute("data-letters-held", "payer:1:2");
      await expect(goOn).toBeFocused();
      const before = (await lifts()).length;
      expect(before).toBe(key === "Enter" ? 1 : 0);
      for (let n = 0; n < 3; n++) await page.keyboard.down(key);
      await page.keyboard.up(key);
      expect(await lifts(), "a press for another payer").toHaveLength(before);

      await page.keyboard.press(key);
      await expect
        .poll(async () => (await lifts()).at(-1)?.args.id)
        .toBe("payer:1:2");
    },
  );
}
