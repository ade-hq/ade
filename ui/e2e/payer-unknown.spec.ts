// ADE-986: where nobody knows who pays, the approval card does not name a payment, and a kept letter
// says its reason once on each overview.
import { expect, test, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  eachReason,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const paid_elsewhere = {
  kind: "unreadable",
  path: "/home/me/.claude/settings.json",
} as const;

test.use({ viewport: { width: 390, height: 844 } });

async function stand(page: Page, setup: Partial<ControlSetup>) {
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
}

test(
  "the card names no payment where nobody knows who pays",
  { tag: "@chromium" },
  async ({ page }) => {
    const known = eachReason();
    const unknown = (["overage_account", "standing_role"] as const).map(
      (reason, index) => {
        const card = eachReason()[reason];
        card.reasons = index ? ["payer_unknown", reason] : ["payer_unknown"];
        card.subject.terms = { ...card.subject.terms, paid_elsewhere };
        return card;
      },
    );
    const paying = [
      known.overage_account,
      known.api_account,
      known.standing_role,
      known.unmeasured_limit,
    ];
    await stand(page, { approvals: [...unknown, ...paying] });
    await page.goto(`/?project=${teamId}`);
    await page.getByRole("button", { name: "Показать все (6)" }).click();
    for (const card of [...paying, ...unknown]) {
      const shown = page.locator(`[data-approval="${card.id}"]`);
      await shown.locator(".approval-row").click();
      const label = (name: string) =>
        shown
          .locator(".approval-facts dt")
          .filter({ hasText: new RegExp(`^${name}$`) });
      await expect(label("Аккаунт")).toHaveCount(1);
      const { account_kind } = card.subject.terms;
      const names = !card.reasons.includes("payer_unknown");
      await expect(label("Оплата")).toHaveCount(names ? 1 : 0);
      await expect(label("Платная работа после лимита")).toHaveCount(
        names && account_kind === "subscription" ? 1 : 0,
      );
    }
  },
);

test(
  "a kept letter says why once, in the small line and in the project",
  { tag: "@chromium" },
  async ({ page }) => {
    const source = terminals.find(({ id }) => id === workerTerminal)!;
    const tab: Common_Terminal = {
      ...source,
      agent: {
        ...source.agent!,
        state: "waiting_input",
        session: { ...source.agent!.session, verification: "verified" },
      },
      unread_mail: true,
      unread_mail_count: 1,
      waits: {
        id: "unread:1:1796718330000",
        reason: "unread",
        since: ago(12),
        paid_elsewhere,
      },
    };
    const setup = nothingWaits();
    setup.waiting.terminals = [tab];
    await stand(page, {
      ...setup,
      unreadWait: "unread_wait_routing",
      roles: roles.map((role) =>
        role.id === workerRole
          ? { ...role, control: { ...role.control!, set: "worker" } }
          : role,
      ),
    });
    const why = /не читается, поэтому adehq не знает, кто оплачивает работу/g;
    await page.goto("/?section=overview");
    const row = page.locator(`[data-waiting="${workerTerminal}"]`);
    await expect(row.locator(".waiting-title")).toHaveText(/: есть письмо$/);
    await expect(row.locator(".waiting-where")).toHaveText(why);
    expect((await row.innerText()).match(why)).toHaveLength(1);

    await page.goto(`/?project=${teamId}`);
    const own = page.locator(".ov-agent-wait");
    await expect(own).toContainText("есть письмо. Файл настроек");
    expect((await own.innerText()).match(why)).toHaveLength(1);
  },
);
