// ADE-530: a lead or PM that stands without its open wait does not hear its
// messages, and both rosters and its tab say so. The core is the bridge of
// `control-core.ts`: no real core, client or account.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  publishTerminal,
  roles,
  teamId,
  terminals,
} from "./support/control-core";

const labels = {
  ru: {
    deaf: "не слышит сообщения",
    read: "Дать прочитать",
    pm: "ПМ",
    lead: "Лид разработки",
    limited: "Лид интеграции",
    worker: "Разработчик",
  },
  en: {
    deaf: "does not hear messages",
    read: "Have it read them",
    pm: "PM",
    lead: "Development lead",
    limited: "Integration lead",
    worker: "Developer",
  },
} as const;

type Language = keyof typeof labels;
type Fields = Pick<Common_Terminal, "deaf" | "waits" | "unread_mail"> & {
  unread_mail_count?: number;
  read_waiting_mail?: true;
};

/** A verified role that stands at its prompt. */
function tab(
  index: number,
  title: string,
  fields: Fields = {},
): Common_Terminal {
  const base = terminals[0]!;
  const agent = base.agent!;
  return {
    ...base,
    id: `01a254bc-f780-7002-8002-5eed0000053${index}`,
    title,
    title_user: title,
    position: index,
    ...fields,
    agent: {
      ...agent,
      role_id: `01a254bc-f780-7003-8003-5eed0000053${index}`,
      state:
        fields.waits?.reason === "limit_reset" ? "at_limit" : "waiting_input",
      state_since: ago(4),
      idle_confirmed_at: ago(3),
      session: { ...agent.session, verification: "verified", resumable: true },
    },
  };
}

function team(language: Language) {
  const text = labels[language];
  return {
    pm: tab(0, text.pm, { deaf: true }),
    lead: tab(1, text.lead, {
      deaf: true,
      unread_mail: true,
      unread_mail_count: 3,
      read_waiting_mail: true as const,
      waits: { id: "unread:1:1796718330000", reason: "unread", since: ago(4) },
    }),
    // Its own wait comes first in its tab.
    limited: tab(2, text.limited, {
      deaf: true,
      waits: { id: "limit_reset:1", reason: "limit_reset", since: ago(4) },
    }),
    worker: tab(3, text.worker),
  };
}

const sets = ["pm", "lead", "lead", "worker"] as const;

async function open(
  page: Page,
  tabs: Common_Terminal[],
  language: Language,
  width: number,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  const base = roles[0]!;
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: tabs,
    roles: tabs.map((item, index) => ({
      ...base,
      id: item.agent!.role_id,
      key: `role-${index + 1}`,
      title: item.title,
      terminal_id: item.id,
      state: item.agent!.state,
      control: { ...base.control!, set: sets[index]! },
    })),
    dialogueRead: {
      state: "unavailable",
      client: "claude_code",
      reason: "session_pending",
    },
  });
}

async function frame(page: Page, info: TestInfo, name: string) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(page.viewportSize()!.width);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`ade-530-${name}.png`),
    animations: "disabled",
  });
}

for (const language of ["ru", "en"] as const) {
  const { deaf, read } = labels[language];
  for (const width of [390, 1024, 1200, 1440]) {
    test(`both rosters mark a lead or PM that does not hear its messages, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      const { pm, lead, limited, worker } = team(language);
      await open(page, [pm, lead, limited, worker], language, width);
      for (const [place, url, row] of [
        [
          "roster",
          `/?project=${teamId}&tab=agents`,
          (item: Common_Terminal) =>
            page.locator(`[data-opener="roster:${item.id}"]`),
        ],
        [
          "global",
          "/?section=agents",
          (item: Common_Terminal) =>
            page.locator(`a.agent-row[data-role="${item.agent!.role_id}"]`),
        ],
      ] as const) {
        await page.goto(url);
        for (const item of [pm, lead, limited]) {
          const mark = row(item).getByText(deaf, { exact: true });
          await expect(mark).toBeVisible();
          // Whole pixels: the mark is neither cut off nor outside its row.
          expect(
            await mark.evaluate((element) => {
              const mark = element.getBoundingClientRect();
              const row = element.closest(".agent-row")!;
              const bounds = row.getBoundingClientRect();
              return (
                Math.floor(mark.left) >= Math.floor(bounds.left) &&
                Math.floor(mark.right) <= Math.ceil(bounds.right) &&
                element.scrollWidth <= element.clientWidth
              );
            }),
          ).toBe(true);
        }
        await expect(row(worker)).toBeVisible();
        await expect(row(worker).getByText(deaf)).toHaveCount(0);
        // What to do stands in the role's own tab only, which the page keeps hidden here.
        await expect(
          page.getByRole("button", { name: read }).filter({ visible: true }),
        ).toHaveCount(0);
        await frame(page, info, `${place}-${language}-${width}`);
      }
    });

    test(`the tab of such a role says it until it hears again, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      const { pm, lead, limited, worker } = team(language);
      await open(page, [pm, lead, limited, worker], language, width);
      const header = page.locator(".project-terminals .role-tab-header");
      const details = header.getByRole("button", {
        name:
          language === "ru" ? /^Об агенте(?:$|,)/ : /^About the agent(?:$|,)/,
      });
      const visit = async (item: Common_Terminal) => {
        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${item.id}`,
        );
        if (width === 390) {
          await expect(
            page.locator(
              '.project-terminals .terminal-tab[aria-selected="true"] .terminal-tab-name',
            ),
          ).toContainText(item.title);
          await expect(details).toBeVisible();
          await details.click();
          await expect(
            header.getByRole("heading", { name: item.title, exact: true }),
          ).toBeVisible();
          await details.click();
        } else {
          await expect(
            header.getByRole("heading", { name: item.title, exact: true }),
          ).toBeAttached();
        }
      };
      const mark =
        width === 390
          ? header
              .locator(".role-summary > .deaf-mark")
              .getByText(deaf, { exact: true })
          : header.getByText(deaf, { exact: true });
      const button = header.getByRole("button", { name: read, exact: true });
      const marked = async (available: boolean) => {
        await expect(mark).toBeVisible();
        if (!available) {
          await expect(button).toHaveCount(0);
          return;
        }
        await expect(button).toBeVisible();
        const [above, below] = [
          await mark.boundingBox(),
          await button.boundingBox(),
        ];
        expect(below!.y).toBeGreaterThanOrEqual(above!.y + above!.height);
        expect(below!.height).toBeGreaterThanOrEqual(24);
      };
      const unmarked = async () => {
        await expect(header.getByText(deaf, { exact: true })).toHaveCount(0);
        await expect(button).toHaveCount(0);
      };

      await visit(limited);
      await unmarked();
      await visit(worker);
      await unmarked();
      await visit(lead);
      await marked(true);
      await frame(page, info, `tab-lead-${language}-${width}`);
      await visit(pm);
      await marked(false);
      await frame(page, info, `tab-pm-${language}-${width}`);

      // Claude Code can go on by itself at the reset, so its limit is no wait of the tab yet.
      await publishTerminal(page, {
        ...pm,
        agent: { ...pm.agent!, state: "at_limit" },
      });
      await expect(button).toHaveCount(0);
      await expect(mark).toBeVisible();

      const { deaf: _, ...hears } = pm;
      await publishTerminal(page, hears);
      await unmarked();
    });
  }
}
