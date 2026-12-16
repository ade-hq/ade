import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { readFileSync } from "node:fs";
import type { Args, Result } from "../src/ipc/wire";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type View = Result<"local_models.get">;

const catalogue = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/src/local_models/catalogue.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as Omit<View["catalogue"][number], "fit">[];

const sizes = [
  { width: 390, height: 844 },
  { width: 1024, height: 900 },
  { width: 1200, height: 900 },
  { width: 1440, height: 900 },
] as const;

function bridge(setup: FixtureBuild & { catalogue: typeof catalogue }) {
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  const started = "2026-12-15T02:00:00.000Z";
  const limits = {
    max_frame_bytes: 4_194_304,
    max_inflight: 64,
    max_input_bytes: 65_536,
    input_queue_bytes: 1_048_576,
    max_snapshot_bytes: 2_097_152,
    journal_events: 10_000,
    journal_ms: 600_000,
    max_sub_pending: 2_000,
    max_outbound_bytes: 16_777_216,
    hello_timeout_ms: 5_000,
  };
  const core = {
    instance_id: epoch,
    version: "0.1.0",
    build: setup.build,
    state: "ready",
    boot: "e2e",
    started_at: started,
  };
  const coreData = {
    core,
    store: {
      state: "ok",
      schema_version: 15,
      path: "/home/owner/.local/state/ade/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    git: { available: true, version: "2.53.0" },
    environment: { source: "login_shell", warning: null, read_at: started },
  };
  const local: View = {
    runtime: "ollama",
    state: "unchecked",
    version: null,
    models: [],
    ram_available_bytes: 6 * 1024 ** 3,
    vram_available_bytes: 5 * 1024 ** 3,
    catalogue: setup.catalogue.map((model) => ({
      ...model,
      fit:
        model.tag === "qwen3:8b"
          ? "insufficient"
          : model.tag === "qwen2.5-coder:7b"
            ? "tight"
            : "fits",
    })),
    job: null,
    problem: null,
  };
  let checks = 0;
  let cancelRefused = false;
  function modelAction(args: Args<"local_models.action">): View {
    switch (args.action) {
      case "refresh":
        if (local.state === "connected") break;
        local.state = checks++ === 0 ? "unavailable" : "available";
        local.version = local.state === "available" ? "0.18.0" : null;
        break;
      case "connect":
        local.state = "connected";
        local.models = setup.catalogue.slice(0, 2).map((model) => ({
          tag: model.tag,
          digest: model.manifest_digest,
          bytes: model.download_bytes,
        }));
        break;
      case "pull":
        local.job = {
          id: epoch,
          kind: "pull",
          state: "running",
          tag: args.tag,
          completed_bytes: 241_000_000,
          total_bytes: 522_653_767,
          reply: "",
          problem: null,
        };
        break;
    }
    return local;
  }

  window.addEventListener("ade-fixture-pull-error", () => {
    if (local.job) {
      local.job.state = "failed";
      local.job.problem = { code: "store_unreadable", path: "/srv/ollama" };
    }
  });

  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let next = 1;
  let index = 0;
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };

  const handlers: Record<
    string,
    (args: Args<"local_models.action">) => object
  > = {
    "core.status": () => ({
      ...coreData,
      projects_root: "/home/owner/project",
      limits,
    }),
    "events.subscribe": () => ({
      sub: 1,
      cursor: { epoch, ev: 1 },
      snapshot: {
        core: coreData,
        projects: [],
        worktrees: [],
        terminals: [],
        operations: [],
      },
    }),
    "events.unsubscribe": () => ({ sub: 1 }),
    "terminal.list": () => ({ terminals: [] }),
    "local_models.get": () => {
      if (cancelRefused && local.job?.state === "running")
        local.job.completed_bytes = 242_000_000;
      return local;
    },
    "local_models.action": modelAction,
  };

  Object.assign(window, {
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = next++;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "desktop_build":
            return setup.desktop;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: Args<"local_models.action">;
            };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: [],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            } else if (frame.t === "req") {
              const handler = handlers[frame.op];
              const refused =
                frame.op === "local_models.action" &&
                frame.args.action === "cancel";
              if (refused) cancelRefused = true;
              send(
                handler && !refused
                  ? {
                      t: "res",
                      id: frame.id,
                      ok: true,
                      ev: 1,
                      result: handler(frame.args),
                    }
                  : {
                      t: "res",
                      id: frame.id,
                      ok: false,
                      ev: 1,
                      error: {
                        code: refused ? "conflict" : "unsupported",
                        message: refused
                          ? "Cancel rejected in fixture"
                          : "Unsupported in this fixture",
                        retryable: false,
                        admitted: false,
                        details: {},
                      },
                    },
              );
            }
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function expectRailLabel(nav: Locator, name: string) {
  const link = nav.getByRole("link", { name, exact: true });
  await expect(link).toHaveAttribute("aria-current", "page");
  const label = link.getByText(name, { exact: true });
  expect(
    await label.evaluate((el) => el.scrollWidth <= el.clientWidth),
    "the active rail label fits without clipping",
  ).toBe(true);
}

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  railLabel?: string,
) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    document.querySelector(".shell")?.scrollTo(0, 0);
    window.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width;
  const path = (suffix = "") =>
    info.outputPath(
      `${info.project.name}-${String(width)}-local-models-${name}${suffix}.png`,
    );
  await shot(page, { path: path(), fullPage: true, animations: "disabled" });
  if (width === 1024 || (width === 390 && railLabel)) {
    await page.locator(".topbar-menu").click();
    const drawer = page.locator("dialog.drawer[open]");
    await expect(drawer).toBeVisible();
    if (railLabel) await expectRailLabel(drawer, railLabel);
    await shot(page, { path: path("-rail"), animations: "disabled" });
    await page.keyboard.press("Escape");
  } else if (railLabel) {
    await expectRailLabel(page.locator(".sections"), railLabel);
  }
}

test("a Resources bookmark opens the new Local Models route", async ({
  page,
}) => {
  await page.goto(
    "/?section=resources&view=local-models&scope=demo-lotos&data=worst",
  );
  await expect(page).toHaveURL(/\/\?section=local-models&data=worst$/);
  const heading = page.getByRole("heading", {
    level: 2,
    name: "Локальные модели",
  });
  await expect(heading).toBeVisible();
  await page.reload();
  await expect(heading).toBeVisible();
});

for (const viewport of sizes) {
  test(`Local models in Russian at ${viewport.width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize(viewport);
    await addCoreBridge(page, bridge, { catalogue });
    await page.goto("/?section=resources");
    const resources = page.locator('[data-section="resources"]');
    await expect(
      resources.getByRole("heading", { name: "Ресурсы" }),
    ).toBeVisible();
    await expect(
      resources.getByRole("button", { name: "Локальные модели" }),
    ).toHaveCount(0);
    if (viewport.width === 390) {
      const parts = resources.getByRole("group", { name: "Что показать" });
      await expect(parts).toHaveCSS("flex-wrap", "nowrap");
      await expect(parts).toHaveCSS("overflow-x", "auto");
    }
    const rail = page.locator(".sections");
    const drawer = page.locator("dialog.drawer");
    if (viewport.width < 1200) await page.locator(".topbar-menu").click();
    const link = (viewport.width < 1200 ? drawer : rail).getByRole("link", {
      name: "Локальные модели",
      exact: true,
    });
    await expect(link).toHaveAttribute("href", "/?section=local-models");
    await link.click();
    await expect(page).toHaveURL(/\/\?section=local-models$/);
    if (viewport.width >= 1200)
      await expect(link).toHaveAttribute("aria-current", "page");
    const pageBody = page.locator('[data-usage="local-models"]');
    await expect(
      pageBody.getByRole("heading", { level: 2, name: "Локальные модели" }),
    ).toBeFocused();
    await expect(pageBody.getByText("Ollama не запущена")).toBeVisible();
    await expect(
      pageBody.getByRole("group", { name: "Что показать" }),
    ).toHaveCount(0);
    await expect(
      pageBody.getByRole("button", { name: "Скачать", exact: true }),
    ).toHaveCount(0);
    if (viewport.width >= 1200)
      await expect(page.locator(".sections")).toBeVisible();
    await capture(page, info, "unavailable");

    await pageBody.getByRole("button", { name: "Проверить снова" }).click();
    await pageBody
      .getByRole("button", { name: "Подключить", exact: true })
      .click();
    const installed = pageBody.getByRole("region", {
      name: "Установленные модели",
    });
    await expect(installed.getByText("smollm2:135m")).toBeVisible();
    await expect(
      pageBody.getByRole("button", { name: "Не использовать в adehq" }),
    ).toBeVisible();
    const modelList = pageBody.getByRole("region", { name: "Каталог моделей" });
    const row = (tag: string) =>
      modelList.getByRole("listitem").filter({
        has: page.getByRole("link", { name: tag, exact: true }),
      });
    const download = (tag: string) =>
      row(tag).getByRole("button", { name: "Скачать", exact: true });
    await expect(modelList.getByText("Свободно ОЗУ · 6 ГиБ")).toBeVisible();
    await expect(
      modelList.getByText("Свободно видеопамяти · 5 ГиБ"),
    ).toBeVisible();
    await expect(row("qwen3:4b").getByText("Подойдёт")).toBeVisible();
    await expect(row("qwen2.5-coder:7b").getByText("Впритык")).toBeVisible();
    await expect(row("qwen3:8b").getByText("Не хватит памяти")).toBeVisible();
    await expect(download("qwen3:8b")).toBeEnabled();
    await capture(page, info, "ru-connected", "Локальные модели");
    await row("qwen3:8b").evaluate((item) =>
      item.scrollIntoView({ block: "end" }),
    );
    await shot(page, {
      path: info.outputPath(
        `${info.project.name}-${viewport.width}-local-models-hardware-fit.png`,
      ),
      animations: "disabled",
    });

    await download("qwen3:0.6b").click();
    await expect(pageBody.getByRole("progressbar")).toHaveAttribute(
      "value",
      "241000000",
    );
    await capture(page, info, "pulling");

    if (viewport.width === 390) {
      await pageBody
        .getByRole("button", { name: "Отмена", exact: true })
        .click();
      await expect(pageBody.getByRole("progressbar")).toHaveAttribute(
        "value",
        "242000000",
      );
      await expect(pageBody.locator(".core-error")).toBeVisible();
    }

    await page.evaluate(() =>
      dispatchEvent(new Event("ade-fixture-pull-error")),
    );
    await expect(
      pageBody.getByRole("button", { name: "Повторить загрузку" }),
    ).toBeVisible();
    await expect(pageBody.getByLabel("Папка моделей Ollama")).toBeVisible();
    await capture(page, info, "error");
  });

  test(`Local models in English at ${viewport.width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize(viewport);
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "en");
    });
    await addCoreBridge(page, bridge, { catalogue });
    await page.goto("/?section=local-models");
    const pageBody = page.locator('[data-section="local-models"]');
    await expect(
      pageBody.getByRole("heading", { level: 2, name: "Local models" }),
    ).toBeVisible();
    await expect(
      pageBody.getByRole("region", { name: "Engines", exact: true }),
    ).toBeVisible();
    await expect(pageBody.getByText("Ollama isn’t running")).toBeVisible();
    await pageBody.getByRole("button", { name: "Check again" }).click();
    await pageBody
      .getByRole("button", { name: "Connect", exact: true })
      .click();
    await expect(
      pageBody.getByRole("region", { name: "Installed models" }),
    ).toContainText("smollm2:135m");
    await expect(
      pageBody.getByRole("region", { name: "Model catalogue" }),
    ).toBeVisible();
    await capture(page, info, "en-connected", "Local models");
  });
}
