import { expect, test } from "@playwright/test";
import {
  accounts,
  addControlCore,
  publishTerminal,
  teamProject,
  terminals,
  updateAccount,
} from "./support/control-core";

type Read = {
  id: number;
  op: string;
  args: Record<string, unknown>;
  at: number;
};

type OpeningWindow = Window & {
  openingReads: Read[];
  releaseOpeningReads: () => Promise<void>;
};

test(
  "project terminals open and share pending account reads",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const terminal = terminals.find((tab) => tab.project_id === teamProject.id)!;
    const account = accounts.find((row) => row.id === terminal.accounts?.[0]?.account_id)!;
    await addControlCore(page, { available: true, approvals: [], sessions: [], consents: [] });
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "en");
      type Bridge = { invoke(command: string, args: unknown): Promise<unknown> };
      const shell = window as unknown as OpeningWindow & { __TAURI_INTERNALS__?: Bridge };
      shell.openingReads = [];
      const pending: Array<() => Promise<unknown>> = [];
      let holding = true;
      shell.releaseOpeningReads = async () => {
        holding = false;
        for (const send of pending.splice(0)) await send();
      };
      const decoder = new TextDecoder();
      function holdReads(bridge: Bridge | undefined) {
        if (!bridge) return bridge;
        const send = bridge.invoke.bind(bridge);
        bridge.invoke = (command, args) => {
          if (holding && command === "core_send" && args instanceof Uint8Array) {
            const frame = JSON.parse(decoder.decode(args.subarray(1))) as Read & { t: string };
            if (frame.t === "req" && ["account.list", "account.project.get"].includes(frame.op)) {
              const { id, op, args: requestArgs } = frame;
              shell.openingReads.push({ id, op, args: requestArgs, at: performance.now() });
              // Accept the send and leave the response pending on this connection.
              pending.push(() => send(command, args));
              return Promise.resolve(null);
            }
          }
          return send(command, args);
        };
        return bridge;
      }
      // Playwright can install the two scripts in either order.
      let bridge = holdReads(shell.__TAURI_INTERNALS__);
      Object.defineProperty(shell, "__TAURI_INTERNALS__", {
        configurable: true,
        get: () => bridge,
        set: (value: Bridge) => { bridge = holdReads(value); },
      });
    });

    const accountReads = async () => (await page.evaluate(() => (window as unknown as OpeningWindow).openingReads)).filter(({ op, args }) =>
      op === "account.list" ? args.client === "claude_code" : args.project_id === teamProject.id,
    );
    const drainedSends = () => page.evaluate(() => new Promise<void>((done) => {
      requestAnimationFrame(() => requestAnimationFrame(() => done()));
    }));
    await page.goto(`/?project=${teamProject.id}&tab=overview`);
    const projectTabs = page.getByRole("tablist", { name: "Project tabs" });
    const terminalTab = projectTabs.getByRole("tab", { name: "Terminals", exact: true });
    await expect.poll(async () => (await accountReads()).map(({ op }) => op)).toEqual(
      expect.arrayContaining(["account.list", "account.project.get"]),
    );
    await drainedSends();
    const atOpening = await accountReads();
    const screenWhileHeld = await page.getByRole("main").ariaSnapshot();
    const canPressWhileHeld = await terminalTab.isVisible();
    console.log(JSON.stringify({ atOpening, canPressWhileHeld }));
    if (!canPressWhileHeld) console.log(`While reads are held:\n${screenWhileHeld}`);

    const phaseCounts = [{ phase: "opening", reads: atOpening.length }];
    for (let turn = 1; turn <= 3; turn++) {
      // The core can update these rows even though its read replies are still pending.
      await publishTerminal(page, { ...terminal, title: `Developer ${turn}` });
      await updateAccount(page, { ...account, label: `Account ${turn}` });
      await drainedSends();
      phaseCounts.push({ phase: `update ${turn}`, reads: (await accountReads()).length });
    }
    const captured = await accountReads();
    const counts = {
      "account.list": captured.filter(({ op }) => op === "account.list").length,
      "account.project.get": captured.filter(({ op }) => op === "account.project.get").length,
    };
    console.log(JSON.stringify({ phaseCounts, counts, captured }));

    const press = async () => {
      const started = Date.now();
      await terminalTab.click({ timeout: 2_000 });
      await expect(terminalTab).toHaveAttribute("aria-selected", "true", { timeout: 1_000 });
      return Date.now() - started;
    };
    if (canPressWhileHeld && await terminalTab.isVisible()) {
      console.log(`Terminals selected by one press in ${await press()} ms while account reads are held`);
    }
    const released = Date.now();
    await page.evaluate(() => (window as unknown as OpeningWindow).releaseOpeningReads());
    await expect(terminalTab).toBeVisible({ timeout: 5_000 });
    console.log(`Terminals visible ${Date.now() - released} ms after releasing only the account replies`);
    if ((await terminalTab.getAttribute("aria-selected")) !== "true") {
      console.log(`Terminals selected by one press in ${await press()} ms after release`);
    }
    expect.soft(canPressWhileHeld, "Terminals was available at opening with background reads pending").toBe(true);
    expect(counts, "identical requests with no answer yet on the same connection").toEqual({
      "account.list": 1,
      "account.project.get": 1,
    });
  },
);
