// ADE-708: an idle agent with a letter that nothing will wake it for waits for
// the owner in «Обзор» and on its project's card (docs/contracts/waiting.md 2).
import { expect, test } from "@playwright/test";
import type {
  Common_TaskMail,
  Common_Terminal,
} from "../src/ipc/wire.generated";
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
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nobodyAnswers } from "./support/raised-core";

const words = {
  ru: {
    row: "Разработчик 2 не прочитал 3 письма от команды",
    card: "есть непрочитанные письма",
    open: /Открыть письма/,
    letters: "Письма",
    queued: "Ждёт агента",
  },
  en: {
    row: "Разработчик 2 has not read 3 messages from the team",
    card: "has unread messages",
    open: /Open Letters/,
    letters: "Letters",
    queued: "Waiting for the agent",
  },
};

const source = terminals.find(({ id }) => id === workerTerminal)!;
const reads: Common_Terminal = {
  ...source,
  deaf: true,
  agent: {
    ...source.agent!,
    state: "waiting_input",
    state_since: ago(12),
    session: { ...source.agent!.session, verification: "verified" },
  },
};
const waits: Common_Terminal = {
  ...reads,
  unread_mail: true,
  unread_mail_count: 3,
  unread_mail_from_owner: false,
  waits: {
    id: "unread:1:1796718330000",
    reason: "unread",
    since: ago(12),
  },
};

const queuedLetters = (events: Common_TaskMail[]): Common_TaskMail[] =>
  events.map((event, index) => ({
    ...event,
    task_id: null,
    notice: {
      event: "ci_final",
      n: null,
      assignment_id: null,
      receipt_id: null,
    },
    text: `CI completed, run ${index + 1}.`,
    delivery: {
      state: "queued",
      reach: "on_read",
      deliveries: 0,
      delivered_at: null,
      acked_at: null,
      nudge: null,
      failed: null,
    },
  }));

for (const language of ["ru", "en"] as const)
  test(
    `an idle agent with unread letters is one row that opens its Letters, ${language}`,
    {
      annotation: {
        type: "why-languages",
        description: "frames of the row and the card in both languages",
      },
    },
    async ({ page }, info) => {
      const text = words[language];
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      // The worker's and the lead's unread events have gone up to the owner, too.
      const setup = nobodyAnswers();
      setup.waiting.questions = [];
      setup.waiting.terminals = [waits];
      const workerEvent = ({ to }: Common_TaskMail) =>
        to.kind === "role" && to.role_id === workerRole;
      const raised = setup.waiting.unread ?? [];
      const letters = queuedLetters(raised.filter(workerEvent));
      setup.waiting.unread = [
        ...letters,
        ...raised.filter((event) => !workerEvent(event)),
      ];
      setup.waiting.thread = letters;
      setup.waiting.roleMail = {
        pageSize: 30,
        updates: letters.map((letter) => ({
          ...letter,
          delivery: {
            ...letter.delivery,
            state: "delivered",
            deliveries: 1,
            delivered_at: ago(1),
          },
        })),
      };
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
        roles: setup.roles.map((role) =>
          role.id === workerRole
            ? { ...role, control: { ...role.control!, set: "lead" } }
            : role,
        ),
      });
      // The frames the PM reads; nothing is asserted by width.
      const frames = async (name: string) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        for (const width of [390, 1024, 1200, 1440]) {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await shot(page, {
            path: info.outputPath(
              `ade-708-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
            fullPage: true,
          });
        }
      };

      await page.goto("/");
      const line = page.locator(
        `.project-item[data-project-id="${teamId}"] .project-item-line`,
      );
      await expect(line).toContainText("Claude Code");
      await frames("projects");
      // Soft: without the rule each place is red by itself.
      await expect.soft(line).toContainText(text.card);

      await page.goto("/?section=overview");
      const unread = page.locator('.waiting-kind[data-kind="unread"]');
      await expect(
        unread.locator(`[data-waiting="${leadRole}"]`),
      ).toBeVisible();
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      await frames("overview");
      await expect.soft(row.locator(".waiting-title")).toHaveText(text.row);
      // The terminal wait and the raised notice refer to the same role.
      const other = unread.locator(`[data-waiting="${workerRole}"]`);
      await expect.soft(other).toHaveCount(0);

      await row.getByRole("button", { name: text.open }).click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
      const inbox = page.getByRole("region", {
        name: text.letters,
        exact: true,
      });
      await expect(
        inbox.getByRole("heading", { name: text.letters }),
      ).toBeFocused();
      await expect(inbox.getByText(text.queued, { exact: true })).toHaveCount(
        3,
      );
      await expect(
        (await controlRequests(page)).filter(({ op }) =>
          ["agent.relaunch", "event.wait", "mail.inbox", "mail.ack"].includes(
            op,
          ),
        ),
      ).toEqual([]);
      // The role still has its separate status line.
      await expect
        .soft(page.locator(".project-panel-terminals .role-tab-notice"))
        .toHaveCount(1);
      await frames("letters");

      // A turn can begin before the agent takes the letters.
      await page.goto("/?section=overview");
      await expect(row).toHaveCount(1);
      await publishTerminal(page, {
        ...waits,
        deaf: undefined,
        agent: { ...waits.agent!, state: "running" },
      });
      await expect(row).toHaveCount(1);
      for (const letter of letters) {
        await waitingCore(page, "mail", letter.id);
        await waitingCore(page, "settle", letter.id);
      }
      await publishTerminal(page, reads);
      await expect(row).toHaveCount(0);
      await expect(other).toHaveCount(0);
    },
  );
