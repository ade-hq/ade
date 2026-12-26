// ADE-751: «Аккаунты» looks for the clients on every opening and after every
// change. The search shows on its button and moves nothing, so a press on an
// account that is under way when it begins or ends is not lost. The core is a
// bridge in the page.
import { expect, test, type Locator, type Page } from "@playwright/test";
import {
  accounts,
  addControlCore,
  keyAccount,
  mainAccount,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  holdAnswers,
  pressThroughAnswer,
  refuseFromLoad,
  releaseAnswers,
} from "./support/late-answer";
import type {
  Common_AccountClientInfo,
  Common_AccountInstallPlan,
} from "../src/ipc/wire.generated";

const sentence = "Ищем программы агентов и их папки…";
const looking = "Ищем…";

const clients = (
  ["claude_code", "codex", "qwen_code", "antigravity"] as const
).map((client): Common_AccountClientInfo => ({
  client,
  installed: true,
  program: `/home/user/.local/bin/${client}`,
  version: "1.0.0",
  home_variable: null,
  default_home: `~/.${client}`,
  multi_account: client !== "antigravity",
  checked_at: new Date().toISOString(),
}));

async function open(
  page: Page,
  width: number,
  options: { accounts?: []; held?: string; refused?: string[] } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addLateAnswers(page, options.held);
  if (options.refused) await refuseFromLoad(page, options.refused);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    clients,
    ...(options.accounts ? { accounts: options.accounts } : {}),
  });
  await page.goto("/?section=settings&settings=accounts");
  const screen = page.getByRole("region", { name: "Аккаунты агентов" });
  await expect(screen).toBeVisible();
  return {
    screen,
    button: screen.getByRole("button", { name: "Найти снова", exact: true }),
    said: screen.getByRole("status").filter({ hasText: sentence }),
    toggle: screen.locator(
      `.account[data-account-id="${mainAccount}"] .account-toggle`,
    ),
  };
}

const place = async (element: Locator) => {
  const box = await element.boundingBox();
  if (!box) throw new Error("Not on the page");
  return box;
};

for (const width of [390, 1440])
  test(`a search leaves the accounts where they are at ${String(width)}px`, async ({
    page,
  }, info) => {
    const { screen, button, said, toggle } = await open(page, width);
    await expect(
      screen.getByText("Установлен, версия 1.0.0", { exact: true }),
    ).toHaveCount(clients.length);
    await expect(button).toBeEnabled();
    await expect(said).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const row = await place(toggle);
    const look = await place(button);
    await shot(page, {
      path: info.outputPath(`accounts-idle-${String(width)}.png`),
    });

    await holdAnswers(page, "account.detect");
    await button.click();
    await answerIsLate(page);
    await expect(button).toBeDisabled();
    // The place comes first: this is what a press depends on.
    expect(await place(toggle)).toEqual(row);
    await expect(button.locator(".status-glyph")).toBeVisible();
    await expect(said).toHaveCount(1);
    // What is known of a client stays in sight.
    await expect(
      screen.getByText("Установлен, версия 1.0.0", { exact: true }),
    ).toHaveCount(clients.length);
    // A press draws the button smaller for a moment.
    await expect.poll(() => place(button)).toEqual(look);
    await shot(page, {
      path: info.outputPath(`accounts-searching-${String(width)}.png`),
    });

    await releaseAnswers(page);
    await expect(button).toBeEnabled();
    await expect(button.locator(".status-glyph")).toBeHidden();
    await expect(said).toHaveCount(0);
    expect(await place(toggle)).toEqual(row);
    await expect.poll(() => place(button)).toEqual(look);
  });

for (const width of [390, 1440])
  test(`the first result leaves the accounts where they are at ${String(width)}px`, async ({
    page,
  }) => {
    const { screen, button } = await open(page, width, {
      held: "account.detect",
    });
    await answerIsLate(page);
    await expect(button).toBeDisabled();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const rows = await screen.locator(".account-toggle").all();
    // Accounts of two clients: each client above adds its own line.
    await expect(screen.locator(".accounts-list")).toHaveCount(2);
    const before = await Promise.all(rows.map(place));
    await releaseAnswers(page);
    await expect(
      screen.getByText("Установлен, версия 1.0.0", { exact: true }),
    ).toHaveCount(clients.length);
    expect(await Promise.all(rows.map(place))).toEqual(before);
  });

test("a press on an account holds while a search ends at 390px", async ({
  page,
}) => {
  const { button, toggle } = await open(page, 390);
  await expect(button).toBeEnabled();
  await holdAnswers(page, "account.detect");
  await button.click();
  await answerIsLate(page);
  const moved = await pressThroughAnswer(page, toggle, () =>
    expect(button).toBeEnabled(),
  );
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(moved).toBeLessThan(1);
});

for (const width of [390, 1440])
  test(`the first search stands beside clients without accounts at ${String(width)}px`, async ({
    page,
  }, info) => {
    const { screen, button, said } = await open(page, width, {
      accounts: [],
      held: "account.detect",
    });
    await answerIsLate(page);
    // The clients are on the page before anything is found.
    await expect(
      screen.getByText("Аккаунтов пока нет.", { exact: true }),
    ).toHaveCount(clients.length);
    await expect(button).toBeDisabled();
    await expect(said).toHaveCount(1);
    await expect(screen.getByText(looking, { exact: true })).toHaveCount(
      clients.length,
    );
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await shot(page, {
      path: info.outputPath(`accounts-first-search-${String(width)}.png`),
    });
    await releaseAnswers(page);
    await expect(button).toBeEnabled();
    await expect(said).toHaveCount(0);
    await expect(screen.getByText(looking, { exact: true })).toHaveCount(0);
  });

test("a search that fails leaves no client waiting at 390px", async ({
  page,
}) => {
  const { screen, button } = await open(page, 390, {
    refused: ["account.detect"],
  });
  await expect(
    screen.getByText("Не удалось проверить программы агентов и их папки.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(button).toBeEnabled();
  await expect(screen.getByText(looking, { exact: true })).toHaveCount(0);
});

// ADE-815: first answers taller than «Ищем…»: a client that is not installed,
// with its link and button, and a version of the longest size the wire allows.
const longVersion = `2.1.0-nightly.${"1234567890".repeat(5)}`;
const longSentence = `Установлен, версия ${longVersion}`;

const installPlan: Common_AccountInstallPlan = {
  platform: "linux",
  command: "bash <script>",
  script_url: "https://example.test/install.sh",
  source_host: "example.test",
  other_hosts: [],
  files: ["~/.local/bin/client"],
  profile_edit: "none",
  profile_files: [],
  notes: [],
};

// Claude Code and Antigravity are not installed, Codex and Qwen Code are.
const mixed = clients.map((info): Common_AccountClientInfo => {
  if (info.client === "codex") return { ...info, version: longVersion };
  if (info.client === "qwen_code") return info;
  return {
    ...info,
    installed: false,
    program: null,
    version: null,
    install: installPlan,
  };
});

// Antigravity has no «⋯» in its head; an account of its own stands under it.
const antigravityAccounts = accounts
  .filter((account) => account.id === keyAccount)
  .map((account) => ({
    ...account,
    id: "01a254bc-f780-7004-8004-5eed00000815",
    client: "antigravity" as const,
    label: "Antigravity",
  }));

async function openMixed(page: Page, width: number, height: number) {
  await page.setViewportSize({ width, height });
  await addLateAnswers(page, "account.detect");
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    clients: mixed,
    accounts: [...accounts, ...antigravityAccounts],
  });
  await page.goto("/?section=settings&settings=accounts");
  const screen = page.getByRole("region", { name: "Аккаунты агентов" });
  await answerIsLate(page);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return {
    screen,
    button: screen.getByRole("button", { name: "Найти снова", exact: true }),
  };
}

// How far what scrolls around an element has scrolled.
const scrolled = (element: Locator) =>
  element.evaluate((node) => {
    let left = 0;
    let top = 0;
    for (let at = node.parentElement; at; at = at.parentElement) {
      left += at.scrollLeft;
      top += at.scrollTop;
    }
    return { left, top };
  });

// A place in the page's own content: the case scrolls between some measures, as
// a trial press brings a button into view.
const inPage = async (element: Locator) => {
  const box = await place(element);
  const { left, top } = await scrolled(element);
  return { ...box, x: box.x + left, y: box.y + top };
};

for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1440, 900],
] as const)
  test(
    `a first answer of mixed heights leaves the accounts where they are at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "the head of a client is one line or two by the width of the card, and at 1440 only Antigravity's could grow",
      },
    },
    async ({ page }, info) => {
      const { screen } = await openMixed(page, width, height);
      const rows = screen.locator(".account-toggle");
      // Three of Claude Code, one of Codex, one of Antigravity.
      await expect(rows).toHaveCount(5);
      const places = async () =>
        Promise.all((await rows.all()).map((row) => inPage(row)));
      const before = await places();
      const frame = (name: string) =>
        shot(page, {
          path: info.outputPath(`accounts-${name}-${String(width)}.png`),
          fullPage: true,
        });
      await frame("before-answer");
      const atRest = await scrolled(screen);

      await releaseAnswers(page);
      await expect(
        screen.getByText("Не установлен", { exact: true }),
      ).toHaveCount(2);
      await expect(screen.getByText(longSentence, { exact: true })).toHaveCount(
        1,
      );
      expect(await places()).toEqual(before);
      // The answer does not move the scroll either.
      expect(await scrolled(screen)).toEqual(atRest);
      await frame("after-answer");

      // The link and the button are there by name, at their full size, and
      // nothing lies over the middle of the button.
      for (const client of ["claude_code", "antigravity"]) {
        const section = screen.locator(
          `section.accounts-client[data-client="${client}"]`,
        );
        await expect(
          section.getByRole("link", { name: "Как установить", exact: true }),
        ).toBeVisible();
        const install = section.getByRole("button", {
          name: "Установить",
          exact: true,
        });
        expect((await place(install)).height).toBeGreaterThanOrEqual(44);
        // Its box ends before the card or the warning under the head.
        const box = await place(install);
        const below = section.locator(".accounts-warning, .account").first();
        expect(box.y + box.height).toBeLessThanOrEqual((await place(below)).y);
        await install.click({ trial: true });
      }

      // A version that does not fit opens on a press, and by keyboard.
      if (width !== 390) return;

      // The button's frame crosses into the box of «⋯» on the name's line. A
      // press there is the button's, and the middle of «⋯» is still its own.
      const hit = await screen
        .locator(
          'section.accounts-client[data-client="claude_code"] .accounts-client-head',
        )
        .evaluate((head) => {
          const button = head.querySelector(".accounts-install > button");
          const menu = head.querySelector(".more-menu-toggle");
          if (!button || !menu) throw new Error("Not on the page");
          button.scrollIntoView({ block: "center" });
          const seen = button.getBoundingClientRect();
          const under = menu.getBoundingClientRect();
          const inBoth =
            (Math.max(seen.left, under.left) +
              Math.min(seen.right, under.right)) /
            2;
          return {
            crossed:
              seen.left < under.right &&
              under.left < seen.right &&
              seen.top + 2 < under.bottom,
            upperEdge: button.contains(
              document.elementFromPoint(inBoth, seen.top + 2),
            ),
            middleOfMenu: menu.contains(
              document.elementFromPoint(
                under.x + under.width / 2,
                under.y + under.height / 2,
              ),
            ),
          };
        });
      expect(hit).toEqual({
        crossed: true,
        upperEdge: true,
        middleOfMenu: true,
      });

      const version = screen.getByRole("button", {
        name: longSentence,
        exact: true,
      });
      await expect(version).toHaveAttribute("aria-expanded", "false");
      expect(await places()).toEqual(before);
      const closed = await place(version);
      await version.scrollIntoViewIfNeeded();
      const atPress = await scrolled(screen);
      await version.click();
      await expect(version).toHaveAttribute("aria-expanded", "true");
      expect((await place(version)).height).toBeGreaterThan(closed.height);
      expect(
        await version.evaluate((line) => line.scrollWidth <= line.clientWidth),
      ).toBe(true);
      await frame("version-open");
      await version.press("Enter");
      await expect(version).toHaveAttribute("aria-expanded", "false");
      expect(await places()).toEqual(before);
      expect(await scrolled(screen)).toEqual(atPress);

      // The install button by keyboard: the offer opens under its client.
      const claude = screen.locator(
        'section.accounts-client[data-client="claude_code"]',
      );
      await claude
        .getByRole("button", { name: "Установить", exact: true })
        .press("Enter");
      await expect(
        claude.getByRole("group", { name: /Claude Code/ }),
      ).toBeVisible();
      await frame("install-offer");
    },
  );

test(
  "a press on an account holds while a first answer of mixed heights comes at 390px",
  { tag: "@webkit" },
  async ({ page }) => {
    const { screen, button } = await openMixed(page, 390, 844);
    const toggle = screen.locator(
      `.account[data-account-id="${keyAccount}"] .account-toggle`,
    );
    const moved = await pressThroughAnswer(page, toggle, () =>
      expect(button).toBeEnabled(),
    );
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(
      screen.locator('.account-toggle[aria-expanded="true"]'),
    ).toHaveCount(1);
    expect(moved).toBeLessThan(1);
  },
);

test(
  "an install button on a line of its own stands clear of the words at 375px",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const { screen } = await openMixed(page, 375, 812);
    await releaseAnswers(page);
    for (const client of ["claude_code", "antigravity"]) {
      const section = screen.locator(
        `section.accounts-client[data-client="${client}"]`,
      );
      const link = section.getByRole("link", { name: "Как установить" });
      await expect(link).toBeVisible();
      const words = await place(link);
      const box = await place(
        section.getByRole("button", { name: "Установить", exact: true }),
      );
      expect(box.y - (words.y + words.height)).toBeCloseTo(8, 0);
      // And it still ends before the card or the warning under the head.
      const below = section.locator(".accounts-warning, .account").first();
      expect(box.y + box.height).toBeLessThanOrEqual((await place(below)).y);
    }
    await shot(page, {
      path: info.outputPath("accounts-after-answer-375.png"),
      fullPage: true,
    });
  },
);

for (const width of [390, 800]) {
  test(`@webkit ADE-889 frame account discovery at ${width}px`, async ({
    page,
  }, info) => {
    const { said } = await open(page, width, {
      accounts: [],
      held: "account.detect",
    });
    if (width === 800) await page.setViewportSize({ width, height: 600 });
    await answerIsLate(page);
    await expect(said).toHaveText("Ищем программы агентов и их папки…");
    await said.scrollIntoViewIfNeeded();
    await expect(said).toBeInViewport({ ratio: 0.99 });
    await shot(page, {
      path: info.outputPath(`account-discovery-ru-${width}.png`),
    });
    await releaseAnswers(page);
  });
}
