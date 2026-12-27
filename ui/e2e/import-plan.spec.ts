import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountPlan,
  Common_Project,
} from "../src/ipc/wire.generated";
import { accounts, singleProject, teamProject } from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Setup = FixtureBuild & {
  locale: "en" | "ru";
  project: Common_Project;
  accounts: Common_Account[];
  managedPreview?: "reversed" | "matching";
  unrelatedProject?: Common_Project;
};

// The built browser has no desktop file picker. Carry the reviewed IPC values
// through confirmation and a new page load, so the editor has no preset quotas.
function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  const core = {
    version: "0.1.0",
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: new Date().toISOString(),
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    limits,
    store: { state: "ok" },
    git: { available: true, version: null },
    environment: {
      source: "inherited",
      warning: null,
      read_at: core.started_at,
    },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let selected = 0;
  let expired = false;
  let reviewed: Common_AccountPlan | undefined;
  const project = setup.project;
  const unrelated = setup.unrelatedProject;
  const projects = unrelated ? [project, unrelated] : [project];
  const send = (frame: object) => {
    const bytes = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  };
  function answer(frame: Extract<ClientFrame, { t: "req" }>) {
    const reply = (result: object) =>
      send({ t: "res", id: frame.id, ev: 1, ok: true, result });
    switch (frame.op) {
      case "core.status":
        return reply(status);
      case "events.subscribe":
        return reply({
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects,
            accounts: setup.accounts,
            terminals: [],
            roles: [],
            operations: [],
            worktrees: [],
          },
        });
      case "project.list":
        return reply({ root: "/projects", projects });
      case "account.list":
        return reply({ accounts: setup.accounts });
      case "account.detect":
        return reply({ clients: [], candidates: [] });
      case "account.client_icons":
        return reply({ icons: [] });
      case "terminal.list":
        return reply({ terminals: [] });
      case "role.list":
        return reply({ roles: [] });
      case "worktree.list":
        return reply({ worktrees: [] });
      case "account.project.get":
        return reply({
          settings: { project_id: project.id, allowed: [], auto_move: false },
        });
      case "account.plan.get": {
        const saved = sessionStorage.getItem("imported-plan");
        const projectRead = (frame.args as Args<"account.plan.get">).project_id;
        return reply({
          revision: 1,
          mode: projectRead ? "managed" : "template",
          plan: projectRead && saved ? JSON.parse(saved) : null,
          roles: [],
          limits: [],
        });
      }
      case "account.import.preview": {
        const choices = (frame.args as Args<"account.import.preview">).choices;
        const pin = choices?.pins?.[0];
        const matching = setup.managedPreview === "matching";
        const approved = !!(pin?.apply && (matching || pin.reduced));
        const currentAutoMove = setup.managedPreview !== undefined;
        const auto_move = pin?.auto_move ?? currentAutoMove;
        const sources = ["codex-work", "Studio"];
        const currentQuotas = sources.map((source_id, i) => ({
          source_id,
          limit_share_percent: matching && i === 0 ? 35 : null,
          five_hour_share_percent: matching && i === 0 ? 12 : null,
        }));
        const quotas = currentQuotas.map(
          (quota) =>
            pin?.quotas?.find((q) => q.source_id === quota.source_id) ?? quota,
        );
        const unchanged =
          matching &&
          auto_move === currentAutoMove &&
          currentQuotas.every(
            (saved, i) =>
              quotas[i]?.limit_share_percent === saved.limit_share_percent &&
              quotas[i]?.five_hour_share_percent ===
                saved.five_hour_share_percent,
          );
        const labels = setup.accounts.map((row) => row.label);
        const ready = (matching || approved) && !!choices?.holds_reviewed;
        reviewed =
          ready && approved && !unchanged
            ? {
                auto_move,
                overflow: [],
                allowed: setup.accounts.map(({ id, client }, i) => ({
                  account_id: id,
                  client,
                  spend_cap: null,
                  limit_share_percent: quotas[i]!.limit_share_percent,
                  five_hour_share_percent: quotas[i]!.five_hour_share_percent,
                })),
              }
            : undefined;
        return reply({
          preview_id: ready
            ? "01a254bc-f780-7000-8000-5eed00000002"
            : "01a254bc-f780-7000-8000-5eed00000001",
          ready,
          accounts: setup.accounts.map((row, i) => ({
            source_id: sources[i]!,
            label: row.label,
            client: row.client,
            home: row.home.path,
            disposition: "reuse",
            issue: null,
            review: false,
            replacement_required: false,
            paused: false,
            kind: row.kind,
            overage: row.overage,
            current_ceiling: 85,
            switch_ceiling: null,
            ceiling: 85,
            is_default: row.is_default,
          })),
          projects: projects.map(({ id, name }) => ({ id, name })),
          roles: [],
          account_options: [],
          not_imported: [
            "accounts.json/accounts[]/share",
            "accounts.json/projects[]/overflow",
          ],
          pins: [
            {
              name: project.name,
              project_id: project.id,
              disposition: approved
                ? unchanged
                  ? "unchanged"
                  : "update"
                : "keep",
              issue: matching || approved ? null : "confirm_reduced_pin",
              original: matching
                ? sources
                : [sources[0]!, "Archive", sources[1]!],
              reduced: sources,
              omitted: matching
                ? []
                : [{ source_id: "Archive", reason: "unmapped" }],
              current: matching
                ? labels
                : setup.managedPreview
                  ? labels.slice().reverse()
                  : [],
              current_share: null,
              share: null,
              plan: {
                managed: currentAutoMove,
                current_auto_move: currentAutoMove,
                auto_move,
                quotas,
                candidates: [
                  {
                    kind: "implementation",
                    model: "gpt-6.2-sol",
                    accounts: expired ? labels.slice(1) : labels,
                  },
                  { kind: "routine", model: "gpt-6.1-terra", accounts: labels },
                  {
                    kind: "standing",
                    model: null,
                    accounts: [],
                    policy_clients: setup.managedPreview ? [] : ["claude_code"],
                  },
                ],
              },
            },
            ...(unrelated
              ? [
                  {
                    name: unrelated.name,
                    project_id: unrelated.id,
                    disposition: choices?.pins?.[1]?.apply
                      ? "unchanged"
                      : "keep",
                    issue: null,
                    original: sources.slice(1),
                    reduced: sources.slice(1),
                    current: labels.slice(1),
                    current_share: null,
                    share: null,
                    plan: {
                      managed: true,
                      current_auto_move: false,
                      auto_move: false,
                      quotas: currentQuotas.slice(1),
                      candidates: [],
                    },
                  },
                ]
              : []),
            ...(setup.managedPreview
              ? [
                  {
                    name:
                      setup.locale === "ru"
                        ? "Отдельный список"
                        : "Detached pin",
                    project_id: null,
                    disposition: "skipped" as const,
                    issue: null,
                    original: sources,
                    reduced: [],
                    current: [],
                    current_share: null,
                    share: null,
                  },
                ]
              : []),
          ],
        } satisfies Result<"account.import.preview">);
      }
      case "account.import.confirm":
        if (setup.managedPreview === "matching")
          sessionStorage.setItem("import-confirm-requested", "true");
        if (!reviewed) throw new Error("Missing reduced-list approval");
        // The refreshed preview has the same settings but different live candidates.
        if (!expired) {
          expired = true;
          return send({
            t: "res",
            id: frame.id,
            ev: 1,
            ok: false,
            error: {
              code: "invalid_argument",
              message: "Preview expired",
              retryable: false,
              admitted: false,
              details: { reason: "preview_expired" },
            },
          });
        }
        sessionStorage.setItem("imported-plan", JSON.stringify(reviewed));
        return reply({ accounts: 0, pins: 1, roles: 0 });
      default:
        return reply({});
    }
  }
  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: { locale: setup.locale, ownFrame: false },
    __TAURI_INTERNALS__: {
      transformCallback(fn: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, fn);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        if (command === "desktop_build") return setup.desktop;
        if (command === "plugin:dialog|open")
          return selected++
            ? "/fixture/compact.json"
            : "/fixture/accounts.json";
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          return { conn: 1 };
        }
        if (command === "core_send") {
          const frame = JSON.parse(
            new TextDecoder().decode((args as Uint8Array).subarray(1)),
          ) as ClientFrame;
          if (frame.t === "hello")
            send({
              t: "welcome",
              protocol: 1,
              core,
              limits,
              features: ["accounts", "account_plan", "agents"],
              principal: { kind: "owner", via: "peer" },
              grants: [{ ops: ["*"], scope: { kind: "all" } }],
            });
          if (frame.t === "req") answer(frame);
        }
        return null;
      },
    },
  });
}

for (const locale of ["ru", "en"] as const) {
  const strings = locale === "ru" ? ru : en;
  const text = strings.accounts.importRouter;
  const plan = strings.accounts.plan;
  for (const width of [390, 1024, 1200, 1440]) {
    test(`Import a reduced managed plan in ${locale} at ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      const rows = accounts.slice(0, 2).map((account, i) => ({
        ...account,
        label: i ? "Studio" : "Work",
        client: "codex" as const,
        sign_in: { ...account.sign_in, method: "chatgpt" },
        overage: "none" as const,
        home: { ...account.home, path: `/accounts/codex-${i}` },
      }));
      await addCoreBridge<Setup>(page, bridge, {
        locale,
        accounts: rows,
        project: {
          ...teamProject,
          name: locale === "ru" ? "Мастерская" : "Workshop",
        },
      });
      await page.goto("/?section=settings&settings=accounts");
      await page.getByRole("button", { name: text.title }).click();
      const dialog = page.getByRole("dialog");
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(`import-plan-${name}-${locale}-${width}.png`),
          animations: "disabled",
        });
      const pinPreview = dialog.locator(".import-plan");
      const automatic = dialog.getByLabel(plan.automatic);
      const standingClient = strings.accounts.clients.claude_code;
      const expectProposal = async (switching: boolean) => {
        await expect(pinPreview).toContainText(text.proposedPlan);
        await expect(pinPreview).toContainText(
          text.standingHelp(standingClient, false),
        );
        await expect(pinPreview).not.toContainText(
          text.standingHelp(standingClient),
        );
        await expect(pinPreview).not.toContainText(text.adoptPlan);
        await expect(pinPreview).not.toContainText(
          text.switchChange(false, switching),
        );
        await expect(pinPreview).not.toContainText(plan.handover);
        await expect(pinPreview).toContainText(text.switchPreview(switching));
        await expect(automatic).toBeDisabled();
      };
      const captureSwitching = async (name: string, description: string) => {
        const copy = pinPreview.getByText(description, { exact: true });
        await page.evaluate(() => document.fonts.ready);
        await copy.evaluate((node) => node.scrollIntoView({ block: "center" }));
        await expect(copy).toBeInViewport();
        await capture(name);
      };
      for (const file of ["accounts.json", "compact.json"])
        await dialog
          .getByRole("button", { name: text.selectFile(file) })
          .click();
      await dialog
        .getByRole("button", { name: text.preview, exact: true })
        .click();
      const confirm = dialog.getByRole("button", { name: text.confirm });
      await dialog.getByLabel(text.holds).check();
      await dialog.getByRole("button", { name: text.refresh }).click();
      const reducedPrompt = dialog.getByText(text.reasons.confirm_reduced_pin);
      await expect(reducedPrompt).toBeVisible();
      await expect(confirm).toBeDisabled();
      const saveReduced = dialog.getByLabel(text.applyWithout("Archive"));
      await expect(dialog.getByText(text.pinKeep)).toBeVisible();
      await expectProposal(false);
      await captureSwitching("kept-details", text.switchPreview(false));
      if (locale === "en" && width === 1440) {
        const policy = dialog.getByText(text.pinPolicy);
        await page.evaluate(() => document.fonts.ready);
        await policy.evaluate((node) =>
          node.scrollIntoView({ block: "start" }),
        );
        await expect(dialog.getByText(text.pinKeep)).toBeInViewport();
        await capture("preview-keep");
      } else {
        const kept = dialog.getByText(text.pinKeep, { exact: true });
        await kept.evaluate((node) =>
          node.closest("article")!.scrollIntoView({ block: "start" }),
        );
        await expect(kept).toBeInViewport();
        await capture("preview-keep");
      }
      const skip = dialog.getByLabel(text.skipPlan);
      await skip.check();
      const skipped = dialog.getByText(text.pinSkip, { exact: true });
      await expect(skipped).toBeVisible();
      await expect(reducedPrompt).toBeHidden();
      await expect(dialog.locator(".import-omission")).toContainText(
        text.missingAccount,
      );
      await expect(confirm).toBeDisabled();
      await expectProposal(false);
      await expect(saveReduced).not.toBeChecked();
      await expect(saveReduced).toBeDisabled();
      await expect(dialog.locator(".import-orders").last()).toContainText(
        "Work → Studio",
      );
      await captureSwitching("skipped-details", text.switchPreview(false));
      const captureSkipStates = width === 390 || width === 1440;
      if (captureSkipStates) {
        await page.evaluate(() => document.fonts.ready);
        await skipped.evaluate((node) =>
          node.closest("article")!.scrollIntoView({ block: "start" }),
        );
        await expect(skipped).toBeInViewport();
        await capture("preview-skip");
      }
      if (!captureSkipStates) {
        await skipped.evaluate((node) =>
          node.closest("article")!.scrollIntoView({ block: "start" }),
        );
        await expect(skipped).toBeInViewport();
        await capture("preview-skip");
      }
      await skip.uncheck();
      await expect(dialog.getByText(text.pinKeep)).toBeVisible();
      await expect(reducedPrompt).toBeVisible();
      await expect(confirm).toBeDisabled();
      await expectProposal(false);
      await expect(saveReduced).not.toBeChecked();
      await expect(saveReduced).toBeEnabled();
      if (captureSkipStates) {
        await reducedPrompt.evaluate((node) =>
          node.scrollIntoView({ block: "center" }),
        );
        await expect(reducedPrompt).toBeInViewport();
        await capture("preview-restored");
      }
      await saveReduced.check();
      await dialog.getByLabel(plan.automatic).check();
      const work = dialog.locator(".import-quota").first();
      await expect(work.locator("strong")).toContainText("Work (codex-work)");
      await expect(work.locator("small.muted")).toHaveText("(codex-work)");
      const unlimited = work.getByRole("checkbox", { name: plan.unlimited });
      await unlimited.first().uncheck();
      await work.getByLabel(plan.weekly).fill("35");
      await unlimited.last().uncheck();
      await work.getByLabel(plan.short).fill("12");
      await skip.check();
      await expect(skipped).toBeVisible();
      await expectProposal(true);
      await expect(saveReduced).toBeChecked();
      await expect(saveReduced).toBeDisabled();
      await expect(automatic).toBeChecked();
      await expect(work.getByLabel(plan.weekly)).toHaveValue("35");
      await expect(work.getByLabel(plan.weekly)).toBeDisabled();
      await expect(work.getByLabel(plan.short)).toHaveValue("12");
      await expect(work.getByLabel(plan.short)).toBeDisabled();
      await captureSwitching(
        "skipped-with-apply-details",
        text.switchPreview(true),
      );
      await skip.uncheck();
      await expect(saveReduced).toBeChecked();
      await expect(saveReduced).toBeEnabled();
      await expect(automatic).toBeChecked();
      await expect(automatic).toBeEnabled();
      await expect(work.getByLabel(plan.weekly)).toBeEnabled();
      await expect(work.getByLabel(plan.short)).toBeEnabled();
      await expect(pinPreview).toContainText(text.adoptPlan);
      await expect(pinPreview).toContainText(text.standingHelp(standingClient));
      await expect(pinPreview).toContainText(text.switchChange(false, true));
      await expect(pinPreview).toContainText(plan.handover);
      await expect(confirm).toBeDisabled();
      await dialog.getByRole("button", { name: text.refresh }).click();
      await expect(confirm).toBeEnabled();
      const preview = dialog.locator(".import-plan");
      await expect(
        preview.getByText(text.byKind, { exact: true }),
      ).toBeVisible();
      await expect(preview).toHaveCSS("border-block-start-width", "1px");
      await expect(preview).toHaveCSS("border-block-start-style", "solid");
      await expect(dialog.getByText(text.pinUpdate)).toBeVisible();
      const orders = dialog.locator(".import-orders");
      await expect(orders.locator("dt")).toHaveText([
        text.sourceOrder,
        text.currentOrder,
        text.proposedOrder,
      ]);
      await expect(orders.locator("dd")).toHaveText([
        "Work → Archive → Studio",
        text.noPlan,
        "Work → Studio",
      ]);
      const omission = dialog.locator(".import-omission");
      await expect(omission).toContainText("Archive");
      await expect(omission).toContainText(text.missingAccount);
      await expect(
        dialog.getByRole("heading", { name: text.roles, exact: true }),
      ).toHaveCount(0);
      const standing = preview
        .locator(".import-candidates > div")
        .filter({ hasText: strings.core.pickPolicy.kinds.standing });
      await expect(standing).toContainText(text.noCandidate);
      await expect(standing).toContainText(
        text.standingHelp(strings.accounts.clients.claude_code),
      );
      await expect(dialog.getByLabel(text.skipPlan)).toBeVisible();
      await expect(dialog.getByText(text.reviewHint)).toBeVisible();
      await expect(preview).toContainText(text.adoptPlan);
      await expect(preview).toContainText(text.switchChange(false, true));
      await expect(preview).toContainText(
        strings.core.pickPolicy.kinds.implementation,
      );
      await expect(preview).toContainText("Work → Studio");
      await expect(work.getByLabel(plan.weekly)).toHaveValue("35");
      await expect(work.getByLabel(plan.short)).toHaveValue("12");
      await expect(dialog.getByLabel(plan.automatic)).toBeChecked();
      await expect(
        dialog
          .locator(".import-quota")
          .last()
          .getByLabel(plan.unlimited)
          .first(),
      ).toBeChecked();
      const studio = dialog.locator(".import-quota").last();
      await expect(studio.getByLabel(plan.weekly)).toBeHidden();
      await expect(studio.getByLabel(plan.short)).toBeHidden();
      await page.evaluate(() => document.fonts.ready);
      expect(
        await dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBe(0);
      await orders.evaluate((node) =>
        node.closest("article")!.scrollIntoView({ block: "start" }),
      );
      await expect(omission).toBeInViewport({ ratio: 1 });
      await expect(standing).toBeInViewport({ ratio: 1 });
      await capture("preview");
      await preview
        .locator("dl")
        .evaluate((node) => node.scrollIntoView({ block: "center" }));
      await capture("candidates");
      await confirm.evaluate((node) => node.scrollIntoView({ block: "end" }));
      await capture("quotas");
      await captureSwitching("applied-details", text.switchChange(false, true));
      await confirm.click();
      await expect(dialog.getByRole("status")).toContainText(text.refreshed);
      const implementation = preview.locator("dd").first();
      await expect(implementation).toContainText("Studio");
      await expect(implementation).not.toContainText("Work");
      await expect(saveReduced).toBeChecked();
      await expect(dialog.getByLabel(plan.automatic)).toBeChecked();
      await expect(work.getByLabel(plan.weekly)).toHaveValue("35");
      await expect(work.getByLabel(plan.short)).toHaveValue("12");
      await expect(confirm).toBeEnabled();
      await confirm.click();
      await expect(dialog.getByRole("status")).toContainText(
        locale === "ru" ? "Сохранено" : "Saved",
      );
      await page.goto(`/?project=${teamProject.id}&tab=settings`);
      const editor = page.locator(".account-plan");
      const words = strings.accounts.choice;
      const first = editor.locator("li[data-account]").first();
      await expect(first).toContainText("Work");
      await first
        .getByRole("button", { name: `${words.setLimit} · Work` })
        .click();
      await expect(
        first.getByRole("spinbutton", { name: words.limitWeek }),
      ).toHaveValue("35");
      await expect(
        first.getByRole("spinbutton", { name: words.limitFive }),
      ).toHaveValue("12");
      await expect(editor.getByRole("switch")).toBeChecked();
      if (width >= 1024) await expect(page.locator("#projects")).toBeVisible();
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();
      await editor
        .locator("h4")
        .evaluate((node) => node.scrollIntoView({ block: "start" }));
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBe(width);
      await capture("editor");
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture("editor-rail");
      }
    });

    test(`Preview an existing plan and a server-skipped pin in ${locale} at ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      const projectName = locale === "ru" ? "Мастерская" : "Workshop";
      await addCoreBridge<Setup>(page, bridge, {
        locale,
        project: { ...teamProject, name: projectName },
        accounts: accounts.slice(0, 2).map((account, index) => ({
          ...account,
          label: index ? "Studio" : "Work",
          client: "codex",
          sign_in: { ...account.sign_in, method: "chatgpt" },
          overage: "none",
          home: { ...account.home, path: `/accounts/codex-${index}` },
        })),
        managedPreview: "reversed",
      });
      await page.goto("/?section=settings&settings=accounts");
      await page.getByRole("button", { name: text.title }).click();
      const dialog = page.getByRole("dialog");
      for (const file of ["accounts.json", "compact.json"])
        await dialog
          .getByRole("button", { name: text.selectFile(file) })
          .click();
      await dialog
        .getByRole("button", { name: text.preview, exact: true })
        .click();
      const managed = dialog.locator(".import-row").filter({
        has: page.getByRole("heading", { name: projectName, exact: true }),
      });
      const detached = dialog.locator(".import-row").filter({
        has: page.getByRole("heading", {
          name: locale === "ru" ? "Отдельный список" : "Detached pin",
          exact: true,
        }),
      });
      const preview = managed.locator(".import-plan");
      const automatic = managed.getByLabel(plan.automatic);
      const apply = managed.getByLabel(text.applyWithout("Archive"));
      const skip = managed.getByLabel(text.skipPlan);
      await expect(detached).toContainText(text.pinSkip);
      await expect(detached).toContainText(text.sourceOrder);
      await expect(detached).toContainText("Work → Studio");
      await expect(detached.getByLabel(text.skipPlan)).not.toBeChecked();
      await expect(detached.locator(".import-plan")).toHaveCount(0);
      await expect(managed).toContainText(text.pinKeep);
      await expect(managed.locator(".import-orders")).toContainText(
        "Studio → Work",
      );
      await expect(preview).toContainText(text.proposedPlan);
      await expect(preview).toContainText(text.standingFallback(false));
      await expect(preview).not.toContainText(text.standingFallback(true));
      await expect(preview).not.toContainText(text.keepPlan);
      await expect(preview).toContainText(text.switchPreview(true));
      await expect(automatic).toBeChecked();
      await expect(automatic).toBeDisabled();

      await apply.check();
      await automatic.uncheck();
      await expect(managed).toContainText(text.pinUpdate);
      await expect(preview).toContainText(text.keepPlan);
      await expect(preview).toContainText(text.standingFallback(true));
      await expect(preview).toContainText(text.switchChange(true, false));
      const switchOff = preview.getByText(text.switchChange(true, false));
      await page.evaluate(() => document.fonts.ready);
      expect(
        await dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBe(0);
      await switchOff.evaluate((node) =>
        node.scrollIntoView({ block: "center" }),
      );
      await expect(switchOff).toBeInViewport();
      await shot(page, {
        path: info.outputPath(
          `import-plan-managed-applied-${locale}-${width}.png`,
        ),
        animations: "disabled",
      });

      await skip.check();
      await expect(managed).toContainText(text.pinSkip);
      await expect(preview).toContainText(text.proposedPlan);
      await expect(preview).toContainText(text.standingFallback(false));
      await expect(preview).not.toContainText(text.standingFallback(true));
      await expect(preview).not.toContainText(text.keepPlan);
      await expect(preview).not.toContainText(text.switchChange(true, false));
      await expect(preview).toContainText(text.switchPreview(false));
      await expect(automatic).not.toBeChecked();
      await expect(automatic).toBeDisabled();
      await skip.uncheck();
      await expect(apply).toBeChecked();
      await expect(automatic).not.toBeChecked();
      await expect(automatic).toBeEnabled();
      await expect(preview).toContainText(text.standingFallback(true));
      await expect(preview).toContainText(text.switchChange(true, false));
      await apply.uncheck();
      await expect(managed).toContainText(text.pinKeep);
      await expect(preview).not.toContainText(text.standingFallback(true));
      await expect(preview).toContainText(text.switchPreview(false));
      await expect(
        dialog.getByRole("button", { name: text.confirm }),
      ).toBeDisabled();
    });

    test(`Review edits to a matching plan in ${locale} at ${width}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      const projectName = locale === "ru" ? "Мастерская" : "Workshop";
      const unrelatedName = locale === "ru" ? "Галерея" : "Gallery";
      await addCoreBridge<Setup>(page, bridge, {
        locale,
        project: { ...teamProject, name: projectName },
        unrelatedProject: { ...singleProject, name: unrelatedName },
        accounts: accounts.slice(0, 2).map((account, index) => ({
          ...account,
          label: index ? "Studio" : "Work",
          client: "codex",
          sign_in: { ...account.sign_in, method: "chatgpt" },
          overage: "none",
          home: { ...account.home, path: `/accounts/codex-${index}` },
        })),
        managedPreview: "matching",
      });
      await page.goto("/?section=settings&settings=accounts");
      await page.getByRole("button", { name: text.title }).click();
      const dialog = page.getByRole("dialog");
      for (const file of ["accounts.json", "compact.json"])
        await dialog
          .getByRole("button", { name: text.selectFile(file) })
          .click();
      await dialog
        .getByRole("button", { name: text.preview, exact: true })
        .click();

      const row = dialog.locator(".import-row").filter({
        has: page.getByRole("heading", { name: projectName, exact: true }),
      });
      const unrelatedRow = dialog.locator(".import-row").filter({
        has: page.getByRole("heading", { name: unrelatedName, exact: true }),
      });
      const preview = row.locator(".import-plan");
      const automatic = row.getByLabel(plan.automatic);
      const work = preview.locator(".import-quota").first();
      const weekly = work.getByLabel(plan.weekly);
      const short = work.getByLabel(plan.short);
      const apply = row.getByLabel(text.applyPin);
      const skip = row.getByLabel(text.skipPlan);
      const confirm = dialog.getByRole("button", { name: text.confirm });
      const review = dialog.getByRole("button", { name: text.refresh });
      const pending = row.getByText(text.pinPendingReview(text.refresh), {
        exact: true,
      });
      const expectPending = async () => {
        await expect(pending).toBeVisible();
        await expect(row).not.toContainText(text.pinUnchanged);
        await expect(row).not.toContainText(text.pinUpdate);
        await expect(preview).not.toContainText(text.keepPlan);
        await expect(preview).not.toContainText(text.standingFallback(true));
        await expect(unrelatedRow).toContainText(text.pinUnchanged);
        await expect(confirm).toBeDisabled();
        await expect(review).toBeEnabled();
      };
      const expectUnchanged = async () => {
        await expect(row).toContainText(text.pinUnchanged);
        await expect(pending).toBeHidden();
        await expect(row).not.toContainText(text.pinUpdate);
        await expect(unrelatedRow).toContainText(text.pinUnchanged);
        await expect(automatic).toBeChecked();
        await expect(weekly).toHaveValue("35");
        await expect(short).toHaveValue("12");
        await expect(confirm).toBeEnabled();
      };

      await expect(row.locator(".import-orders dd")).toHaveText([
        "Work → Studio",
        "Work → Studio",
        "Work → Studio",
      ]);
      await apply.check();
      await unrelatedRow.getByLabel(text.applyPin).check();
      await dialog.getByLabel(text.holds).check();
      await expect(confirm).toBeDisabled();
      await review.click();
      await expectUnchanged();

      await automatic.uncheck();
      await expectPending();
      await expect(preview).toContainText(text.switchPreview(false));
      await expect(preview).not.toContainText(text.switchChange(true, false));
      await expect(weekly).toHaveValue("35");
      await expect(short).toHaveValue("12");
      await page.evaluate(() => document.fonts.ready);
      await pending.evaluate((node) =>
        node.closest("article")!.scrollIntoView({ block: "start" }),
      );
      await expect(pending).toBeInViewport({ ratio: 1 });
      expect(
        await dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBe(0);
      await shot(page, {
        path: info.outputPath(
          `import-plan-pending-review-${locale}-${width}.png`,
        ),
        animations: "disabled",
      });

      await skip.check();
      await expect(row).toContainText(text.pinSkip);
      await expect(pending).toBeHidden();
      await expect(apply).toBeChecked();
      await expect(apply).toBeDisabled();
      await expect(automatic).not.toBeChecked();
      await expect(automatic).toBeDisabled();
      await expect(confirm).toBeDisabled();
      await skip.uncheck();
      await expectPending();
      await apply.uncheck();
      await expect(row).toContainText(text.pinKeep);
      await expect(pending).toBeHidden();
      await expect(automatic).not.toBeChecked();
      await expect(automatic).toBeDisabled();
      await expect(confirm).toBeDisabled();
      await apply.check();
      await expectPending();

      await automatic.check();
      await expectPending();
      await review.click();
      await expectUnchanged();

      await weekly.fill("0");
      await expectPending();
      await expect(weekly).toHaveValue("0");
      await expect(short).toHaveValue("12");
      await weekly.fill("35");
      await expectPending();
      await review.click();
      await expectUnchanged();

      await weekly.fill("");
      await expect(weekly).toHaveValue("");
      expect(await weekly.evaluate((input) => input.matches(":invalid"))).toBe(
        true,
      );
      await expectPending();
      await weekly.fill("35");
      expect(await weekly.evaluate((input) => input.matches(":valid"))).toBe(
        true,
      );
      await expectPending();
      await review.click();
      await expectUnchanged();

      await short.fill("101");
      await expect(short).toHaveValue("101");
      expect(await short.evaluate((input) => input.matches(":invalid"))).toBe(
        true,
      );
      await expectPending();
      await short.fill("12");
      expect(await short.evaluate((input) => input.matches(":valid"))).toBe(
        true,
      );
      await expectPending();
      await review.click();
      await expectUnchanged();

      await short.fill("17");
      await expectPending();
      await expect(weekly).toHaveValue("35");
      await expect(short).toHaveValue("17");
      await review.click();
      await expect(row).toContainText(text.pinUpdate);
      await expect(row).not.toContainText(text.pinUnchanged);
      await expect(pending).toBeHidden();
      await expect(preview).toContainText(text.keepPlan);
      await expect(automatic).toBeChecked();
      await expect(weekly).toHaveValue("35");
      await expect(short).toHaveValue("17");
      await expect(confirm).toBeEnabled();

      await short.fill("12");
      await review.click();
      await expectUnchanged();
      const workAccount = dialog.locator(".import-row").filter({
        has: page.getByRole("heading", { name: /^Work ·/ }),
      });
      await workAccount.getByLabel(text.skip, { exact: true }).check();
      await expect(apply).not.toBeChecked();
      await expect(row).toContainText(text.pinKeep);
      await expect(pending).toBeHidden();
      await expect(unrelatedRow).toContainText(text.pinUnchanged);
      await expect(confirm).toBeDisabled();
      await apply.check();
      await expectPending();

      await dialog.getByRole("button", { name: text.cancel }).click();
      await expect(dialog).toBeHidden();
      expect(
        await page.evaluate(() => [
          sessionStorage.getItem("import-confirm-requested"),
          sessionStorage.getItem("imported-plan"),
        ]),
      ).toEqual([null, null]);
    });
  }
}
