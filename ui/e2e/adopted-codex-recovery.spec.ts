import { expect, test } from "@playwright/test";
import type { Common_RoleRecovery } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ahead,
  ago,
  publishTerminal,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const recovered: Common_RoleRecovery = {
  on_reboot: true,
  on_reset: false,
  on_crash: false,
  pm_role_id: null,
  authority: "ade",
  revision: 1,
  duty_role_id: null,
  state: "idle",
  cause: null,
  attempts: 0,
  waiting: null,
  next_check_at: null,
  deadline_at: null,
  last: {
    outcome: "recovered",
    cause: "reboot",
    reason: "fresh_after_billing_with_context",
    replacement_generation: 2,
    at: ago(1),
  },
};

const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const source = terminals[0]!;
const agent = {
  ...source.agent!,
  client: "codex" as const,
  model: "gpt-6.2-sol",
  state: "running" as const,
  notes: [],
  session: {
    ...source.agent!.session,
    client: "codex" as const,
    verification: "verified" as const,
    resumable: true,
    bound_at: ago(2),
  },
};
const copied = { ...source, agent, generation: 2 };

test.use({ locale: "en-US" });

test(
  "a fresh recovery keeps its explanation when the new session waits for input",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [copied],
      recovery: { [workerRole]: recovered },
    });
    await page.goto(url);
    const header = page.locator(".project-terminals .role-tab-header");
    const notice = header.getByText(
      "The previous conversation was not continued: it could not be confirmed that a subscription pays for it. A new session was started and given the context. The previous one is kept.",
      { exact: true },
    );
    await expect(notice).toBeVisible();
    await publishTerminal(page, {
      ...copied,
      agent: { ...agent, state: "waiting_input", state_since: ahead(1) },
    });
    await expect(
      header.locator('.role-tab-state[data-state="waiting_input"]').first(),
    ).toBeVisible();
    await expect(notice).toBeVisible();
  },
);
