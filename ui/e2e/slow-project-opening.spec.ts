import { expect, test } from "@playwright/test";
import { addControlCore, roles, teamProject, terminals } from "./support/control-core";

type Read = {
  id: number;
  op: string;
  args: Record<string, unknown>;
  at: number;
};

test("project terminals share pending account reads across roles", {
  tag: ["@chromium", "@nightly-webkit"],
}, async ({ page }) => {
  const terminal = terminals.find((item) => item.project_id === teamProject.id)!;
  const role = roles.find((item) => item.id === terminal.agent!.role_id)!;
  const secondTerminal = "01a254bc-f780-7009-8009-5eed00000120";
  const secondRole = "01a254bc-f780-7009-8009-5eed00000121";
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: [...roles, { ...role, id: secondRole, key: "reviewer", title: "Reviewer", terminal_id: secondTerminal }],
    terminals: [...terminals, {
      ...terminal,
      id: secondTerminal,
      position: 1,
      title: "Reviewer",
      title_user: "Reviewer",
      agent: { ...terminal.agent!, role_id: secondRole },
    }],
  });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "en");
    type Bridge = { invoke(command: string, args: unknown): Promise<unknown> };
    const shell = window as Window & {
      __TAURI_INTERNALS__?: Bridge;
      openingReads?: Read[];
    };
    const reads: Read[] = [];
    shell.openingReads = reads;
    const decoder = new TextDecoder();
    function holdReads(bridge: Bridge | undefined) {
      if (!bridge) return bridge;
      const send = bridge.invoke.bind(bridge);
      bridge.invoke = (command, args) => {
        if (command === "core_send" && args instanceof Uint8Array) {
          const frame = JSON.parse(decoder.decode(args.subarray(1))) as Read & { t: string };
          if (frame.t === "req" && ["account.list", "account.project.get"].includes(frame.op)) {
            const { id, op, args: requestArgs } = frame;
            reads.push({ id, op, args: requestArgs, at: performance.now() });
            // Accept the send and leave the response pending on the same connection.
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

  const reads = () => page.evaluate(() => (window as Window & { openingReads?: Read[] }).openingReads ?? []);
  const accountReads = async () => (await reads()).filter(({ op, args }) =>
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
  const queuedBeforePress = await accountReads();
  const press = Date.now();
  await terminalTab.click();
  await expect(terminalTab).toHaveAttribute("aria-selected", "true", { timeout: 1_000 });
  console.log(`Terminals selected by one press in ${Date.now() - press} ms with ${queuedBeforePress.length} account reads held`);
  const phaseCounts = [{ phase: "before press", reads: queuedBeforePress.length }];
  await drainedSends();
  phaseCounts.push({ phase: "after press", reads: (await accountReads()).length });
  for (const id of [secondTerminal, terminal.id, secondTerminal]) {
    const roleTab = page.locator(`[role="tab"][data-terminal="${id}"]`);
    await roleTab.click();
    await expect(roleTab).toHaveAttribute("aria-selected", "true");
    await drainedSends();
    phaseCounts.push({ phase: id, reads: (await accountReads()).length });
  }
  const captured = await accountReads();
  const counts = {
    "account.list": captured.filter(({ op }) => op === "account.list").length,
    "account.project.get": captured.filter(({ op }) => op === "account.project.get").length,
  };
  console.log(JSON.stringify({ phaseCounts, counts, captured }));
  expect(counts, "identical requests with no answer yet on the same connection").toEqual({
    "account.list": 1,
    "account.project.get": 1,
  });
});
