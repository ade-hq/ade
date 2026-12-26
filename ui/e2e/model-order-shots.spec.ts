// ADE-26: screenshots of the reviewed catalogue in the order by card memory, in
// Russian at 390, 800 x 600 and 1440 px with the catalogue closed. One computer
// has a 24 GB card with 20 GB free: the 24 GB models are a tight fit and stand
// above the recommended model. The other has the same card with 5.5 GB free:
// no model fits with room, so none is marked. The estimates are those core
// gives for these readings (local-models.md, Catalogue and hardware fit). The
// helpers are those of local-models.spec.ts. This file only takes the
// screenshots and is never merged.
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

const reviewedCatalogue = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/src/local_models/reviewed-catalogue.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as NonNullable<View["reviewed_catalogue"]>;

const licenceExclusions = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/src/local_models/licence-exclusions.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as NonNullable<View["licence_exclusions"]>;

const sizes = [
  { width: 390, height: 844 },
  { width: 1024, height: 900 },
  { width: 1200, height: 900 },
  { width: 1440, height: 900 },
] as const;

function llamaFixture(): NonNullable<View["llama"]> {
  return {
    runtime: {
      pin_version: "b13361",
      download_bytes: 28_895_798,
      installed_version: null,
      staged_version: null,
      can_install: true,
      can_rollback: false,
      process: { state: "stopped" },
      transition: null,
      install: null,
      failure: null,
    },
    models: reviewedCatalogue
      .filter(({ engine }) => engine === "llama.cpp")
      .map(({ name }) => ({ name, installed: false })),
    loaded_model: null,
    download: null,
    disk_available_bytes: 200 * 1024 ** 3,
  };
}

function bridge(
  setup: FixtureBuild & {
    catalogue: typeof catalogue;
    reviewedCatalogue: typeof reviewedCatalogue;
    licenceExclusions: typeof licenceExclusions;
    failFirstLoad?: boolean;
    activeInstall?: NonNullable<View["managed"]>["install"];
    /** Ollama and this llama.cpp model are starting when the page opens. */
    startingModel?: string;
    llama?: NonNullable<View["llama"]>;
    reviewedHardware?: Pick<
      View,
      "gpu_memory" | "reviewed_fit" | "vram_available_bytes"
    >;
  },
) {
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
  const managed: NonNullable<View["managed"]> = {
    pin_version: "0.40.22",
    download_bytes: 1_681_162_041,
    installed_version: null,
    staged_version: null,
    can_install: true,
    can_rollback: false,
    process: { state: "stopped" },
    transition: null,
    install: setup.activeInstall ?? null,
    failure: null,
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
    reviewed_catalogue: setup.reviewedCatalogue,
    reviewed_fit: {
      "Qwen4-35B-A3B": {
        fit: "insufficient",
        placements: ["insufficient", "insufficient"],
      },
      "Qwen3.8-27B": { fit: "insufficient", placements: ["insufficient"] },
      "Inkling-2-Mini": {
        fit: "unknown",
        placements: ["insufficient", "unknown"],
      },
    },
    gpu_memory: [
      { total_bytes: 8 * 1024 ** 3, available_bytes: 5 * 1024 ** 3 },
    ],
    ...setup.reviewedHardware,
    licence_exclusions: setup.licenceExclusions,
    job: null,
    problem: null,
    managed,
    ...(setup.llama && { llama: setup.llama }),
  };
  const starting = [managed, ...(local.llama ? [local.llama.runtime] : [])];
  if (setup.startingModel) {
    for (const engine of starting) {
      engine.installed_version = engine.pin_version;
      engine.can_install = false;
      engine.transition = "starting";
    }
    for (const model of local.llama?.models ?? [])
      model.installed ||= model.name === setup.startingModel;
    window.addEventListener("ade-fixture-start-can-stop", () => {
      for (const engine of starting) engine.can_stop = true;
      if (local.llama) local.llama.starting_model = setup.startingModel;
    });
  }
  let checks = 0;
  let cancelRefused = false;
  let refuseRefresh = setup.failFirstLoad ?? false;

  function llamaAction(
    llama: NonNullable<View["llama"]>,
    command: Extract<
      Args<"local_models.action">,
      { action: "llama" }
    >["command"],
  ) {
    const runtime = llama.runtime;
    switch (command.kind) {
      case "install":
        runtime.install = {
          phase: "downloading",
          downloaded_bytes: 12_500_000,
          total_bytes: runtime.download_bytes,
          failure: null,
        };
        break;
      case "cancel_install":
        if (runtime.install) runtime.install.phase = "cancelled";
        break;
      case "download": {
        const needsEngine =
          !runtime.installed_version && !runtime.staged_version;
        const weights = setup.reviewedCatalogue
          .find(({ name }) => name === command.model)!
          .packages.filter(({ optional }) => !optional)
          .flatMap(({ files }) => files)
          .reduce((bytes, file) => bytes + file.bytes, 0);
        llama.download = {
          name: command.model,
          ...(needsEngine && { installing_engine: true }),
          progress: {
            phase: "downloading",
            downloaded_bytes: needsEngine ? 12_500_000 : 510_000_000,
            total_bytes: weights + (needsEngine ? runtime.download_bytes : 0),
            failure: null,
          },
        };
        break;
      }
      case "cancel_download":
        if (llama.download) llama.download.progress.phase = "cancelled";
        break;
      case "start":
        if (
          runtime.staged_version &&
          llama.models.some(
            (model) => model.name === command.model && model.installed,
          )
        ) {
          runtime.installed_version = runtime.staged_version;
          runtime.staged_version = null;
          runtime.process = {
            state: "running",
            version: runtime.installed_version,
          };
          llama.loaded_model = command.model;
          llama.running = {
            endpoint: "http://127.0.0.1:48123/v1",
            gpus: [1, 2],
          };
        }
        break;
      case "stop":
        runtime.transition = null;
        delete runtime.can_stop;
        delete llama.starting_model;
        runtime.process = { state: "stopped" };
        llama.loaded_model = null;
        delete llama.running;
        break;
    }
  }

  function modelAction(args: Args<"local_models.action">): View {
    switch (args.action) {
      case "llama":
        if (local.llama) llamaAction(local.llama, args.command);
        break;
      case "install_managed":
        managed.install = {
          phase: "downloading",
          downloaded_bytes: 764_000_000,
          total_bytes: managed.download_bytes,
          failure: null,
        };
        break;
      case "cancel_install":
        if (managed.install) managed.install.phase = "cancelled";
        break;
      case "start_managed":
        managed.installed_version = managed.staged_version;
        managed.staged_version = null;
        managed.install = null;
        managed.process = { state: "running", version: managed.pin_version };
        local.state = "connected";
        local.version = managed.pin_version;
        local.using_managed = true;
        local.models = [];
        local.job = null;
        break;
      case "stop_managed":
        managed.transition = null;
        delete managed.can_stop;
        break;
      case "activate_managed":
        managed.failure = { code: "readiness" };
        managed.staged_failed = true;
        break;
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
  window.addEventListener("ade-fixture-install-error", () => {
    if (!managed.install) return;
    managed.install.phase = "failed";
    managed.install.failure = { code: "digest_mismatch" };
  });
  window.addEventListener("ade-fixture-install-ready", () => {
    if (!managed.install) return;
    managed.install.phase = "installed";
    managed.install.downloaded_bytes = managed.download_bytes;
    managed.staged_version = managed.pin_version;
    managed.storage_path = "/home/owner/.local/share/ade/runtimes/ollama";
    managed.can_install = false;
  });
  window.addEventListener("ade-fixture-stage-update", () => {
    managed.staged_version = "0.40.23";
  });
  if (local.llama) {
    const llama = local.llama;
    window.addEventListener("ade-fixture-llama-install-error", () => {
      const install = llama.runtime.install;
      if (!install) return;
      install.phase = "failed";
      install.failure = { code: "digest_mismatch" };
    });
    window.addEventListener("ade-fixture-llama-install-ready", () => {
      const runtime = llama.runtime;
      if (!runtime.install) return;
      runtime.install.phase = "installed";
      runtime.install.downloaded_bytes = runtime.download_bytes;
      runtime.staged_version = runtime.pin_version;
      runtime.can_install = false;
    });
    window.addEventListener("ade-fixture-model-engine-error", () => {
      const download = llama.download;
      if (!download?.installing_engine) return;
      download.progress.phase = "failed";
      download.progress.failure = { code: "digest_mismatch" };
    });
    window.addEventListener("ade-fixture-model-engine-ready", () => {
      const download = llama.download;
      if (!download?.installing_engine) return;
      delete download.installing_engine;
      llama.runtime.staged_version = llama.runtime.pin_version;
      llama.runtime.can_install = false;
      download.progress.downloaded_bytes =
        llama.runtime.download_bytes + 510_000_000;
    });
    window.addEventListener("ade-fixture-model-download-error", () => {
      const download = llama.download;
      if (!download || download.installing_engine) return;
      download.progress.phase = "failed";
      download.progress.failure = { code: "digest_mismatch" };
    });
    window.addEventListener("ade-fixture-llama-download-ready", () => {
      const download = llama.download;
      if (!download) return;
      download.progress.phase = "installed";
      download.progress.downloaded_bytes = download.progress.total_bytes;
      const model = llama.models.find(({ name }) => name === download.name);
      if (model) model.installed = true;
    });
  }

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
              const refreshRefused =
                refuseRefresh &&
                frame.op === "local_models.action" &&
                frame.args.action === "refresh";
              if (refreshRefused) refuseRefresh = false;
              const cancelRequested =
                frame.op === "local_models.action" &&
                frame.args.action === "cancel";
              if (cancelRequested) cancelRefused = true;
              const refused = refreshRefused || cancelRequested;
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
                        message: refreshRefused
                          ? "First refresh rejected in fixture"
                          : cancelRequested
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
  focus?: Locator,
  fullPage = true,
) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    document.querySelector(".shell")?.scrollTo(0, 0);
    window.scrollTo(0, 0);
  });
  await focus?.scrollIntoViewIfNeeded();
  const width = page.viewportSize()?.width;
  const path = (suffix = "") =>
    info.outputPath(
      `${info.project.name}-${String(width)}-local-models-${name}${suffix}.png`,
    );
  if (!fullPage) {
    await expect(page.locator(".app-header.topbar")).toBeInViewport();
  }
  await shot(page, { path: path(), fullPage, animations: "disabled" });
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

async function checkCatalogue(page: Page, info: TestInfo, english: boolean) {
  const name = english ? "Model catalogue" : "Каталог моделей";
  const rail = english ? "Local models" : "Локальные модели";
  const fit = english
    ? "Needs 2 GPUs with 24 GB each"
    : "Нужны 2 видеокарты по 24 ГБ";
  const catalogue = page.getByRole("region", { name, exact: true });
  const rows = catalogue.locator("#reviewed-model-list").getByRole("listitem");
  const excluded = catalogue.locator(".local-models-exclusions");
  const exclusionSummary = excluded.locator("summary");
  await expect(exclusionSummary).toHaveText(
    english ? "Not included by licence" : "Не включены из-за лицензии",
  );
  await expect(exclusionSummary).toBeVisible();
  await expect(excluded.locator("ul")).toBeHidden();
  await expect(rows).toHaveCount(3);
  const summaries = rows.locator("summary");
  await expect(summaries.locator("strong")).toHaveText([
    "Qwen4-35B-A3B",
    "Qwen3.8-27B",
    "Inkling-2-Mini",
  ]);
  const first = summaries.first();
  await expect(first.getByText(fit, { exact: true })).toBeVisible();
  await expect(
    summaries.locator('[data-memory-fit="insufficient"]'),
  ).toHaveText(
    Array<string>(2).fill(
      english ? "Not enough video memory" : "Не хватит видеопамяти",
    ),
  );
  await expect(summaries.locator('[data-memory-fit="unknown"]')).toHaveText(
    english
      ? "Hardware compatibility unknown"
      : "Совместимость с этим компьютером неизвестна",
  );
  const engine = english ? "Engine:" : "Движок:";
  await expect(
    summaries.getByText(`${engine} llama.cpp`, { exact: true }),
  ).toHaveCount(2);
  await expect(
    summaries.last().getByText(`${engine} Strata`, { exact: true }),
  ).toBeVisible();
  const simpleEngines = page.locator(
    '[aria-labelledby="reviewed-models"] + .local-models-engines',
  );
  await expect(simpleEngines.locator(":scope > summary")).toHaveText(
    english ? "Simple engines" : "Простые движки",
  );
  await expect(simpleEngines).toHaveJSProperty("open", false);
  const detail = rows.first().locator(".local-models-review-detail");
  await expect(detail).toBeHidden();
  await first.click();
  const split = detail
    .locator(".local-models-nowrap")
    .filter({ hasText: /^GPU / });
  await expect(split).toHaveText(
    english ? ["GPU 1 60%", "GPU 2 40%"] : ["GPU 1 60 %", "GPU 2 40 %"],
  );
  await expect(split.first()).toBeVisible();
  await expect(split.last()).toBeVisible();
  await expect(detail).toContainText(
    english ? "GPU 1 60%, GPU 2 40%" : "GPU 1 60 %, GPU 2 40 %",
  );
  await expect(
    detail.getByText(english ? "or" : "или", { exact: true }),
  ).toBeVisible();
  await expect(
    detail.getByRole("link", {
      name: english ? "Pinned weight files" : "Закреплённые файлы весов",
    }),
  ).toHaveAttribute("href", /\/tree\/[0-9a-f]{40}$/);
  expect(
    await summaries.evaluateAll((items) =>
      items.every((item) => item.scrollWidth <= item.clientWidth),
    ),
  ).toBe(true);
  await capture(page, info, english ? "en-fit-detail" : "ru-fit-detail", rail);
  await first.click();
  if (page.viewportSize()?.width === 390) {
    await exclusionSummary.click();
    await expect(excluded.getByRole("listitem").locator("strong")).toHaveText([
      "Tencent Hy4-flash",
      "MiniMax-M3.1-Flash",
      "Qwen3.8-Flash-Next",
      "Qwen3.8-2.4T-A95B",
      "Kimi K3.1 Pro",
      "Mistral Large 4 NVFP4",
    ]);
    for (const { sources } of licenceExclusions) {
      for (const source of sources) {
        const link = excluded.getByRole("link", {
          name: source.licence,
          exact: true,
        });
        await expect(link).toBeVisible();
        await expect(link).toHaveAttribute(
          "href",
          `https://huggingface.co/${source.repository}/tree/${source.revision}`,
        );
      }
    }
    await expect(excluded.getByRole("button")).toHaveCount(0);
    await capture(
      page,
      info,
      english ? "en-licence-exclusions" : "ru-licence-exclusions",
    );
    await exclusionSummary.click();
    const all = catalogue.getByRole("button", {
      name: english ? "Show all 16 models" : "Показать все модели (16)",
    });
    await all.click();
    await expect(rows).toHaveCount(16);
    await expect(
      summaries.getByText(`${engine} vLLM`, { exact: true }),
    ).toHaveCount(3);
    await expect(rows.last()).toContainText("GLM-5.3-Flash");
    await catalogue
      .getByRole("button", {
        name: english ? "Show fewer models" : "Свернуть каталог",
      })
      .click();
    await expect(rows).toHaveCount(3);
  }
}

async function checkResources(page: Page, info: TestInfo, english: boolean) {
  const name = english ? "Resources" : "Ресурсы";
  const resources = page.locator('[data-section="resources"]');
  await expect(resources.getByRole("heading", { name })).toBeVisible();
  await expect(
    resources
      .getByRole("group", {
        name: english ? "What to show" : "Что показать",
      })
      .getByRole("button", {
        name: english ? "Model ranking" : "Рейтинг моделей",
        exact: true,
      }),
  ).toBeVisible();
  await expect(
    resources
      .getByRole("group", {
        name: english ? "Breakdown" : "Разбивка",
      })
      .getByRole("button", {
        name: english ? "By model" : "По моделям",
        exact: true,
      }),
  ).toBeVisible();
  await capture(page, info, english ? "en-resources" : "ru-resources", name);
}

async function captureManaged(
  page: Page,
  info: TestInfo,
  language: "ru" | "en",
) {
  const ru = language === "ru";
  const rail = ru ? "Локальные модели" : "Local models";
  const engine = page.getByRole("region", {
    name: ru ? "Ollama под управлением adehq" : "Ollama managed by adehq",
  });
  const install = engine.getByRole("button", {
    name: ru ? /^Установить Ollama/ : /^Install Ollama/,
  });
  await expect(install).toBeHidden();
  await page.locator(".local-models-engines > summary").click();
  await expect(install).toBeVisible();
  await expect(install).not.toHaveClass(/\bprimary\b/);
  await install.click();
  await expect(engine.getByRole("progressbar")).toHaveAttribute(
    "value",
    "764000000",
  );
  await capture(page, info, `${language}-managed-install`, rail);
  await engine
    .getByRole("button", { name: ru ? "Отмена" : "Cancel", exact: true })
    .click();
  await expect(engine.getByRole("progressbar")).toHaveCount(0);
  await install.click();
  await page.evaluate(() =>
    dispatchEvent(new Event("ade-fixture-install-error")),
  );
  await expect(engine.getByRole("alert")).toContainText(
    ru
      ? "Контрольная сумма пакета не совпала"
      : "download failed the checksum check",
  );
  await expect(engine.getByRole("alert")).toContainText(
    ru
      ? "Нажмите «Установить Ollama», чтобы скачать его заново."
      : "Select “Install Ollama” to download it again.",
  );
  await capture(page, info, `${language}-managed-failure`, rail);
  await install.click();
  await page.evaluate(() =>
    dispatchEvent(new Event("ade-fixture-install-ready")),
  );
  await expect(engine.getByRole("status")).toHaveText(
    ru ? "Готова к запуску" : "Ready to start",
  );
  await engine
    .getByRole("button", {
      name: ru ? "Запустить Ollama" : "Start Ollama",
      exact: true,
    })
    .click();
  await expect(engine.getByRole("status")).toHaveText(
    ru ? "Запущена" : "Running",
  );
  await capture(page, info, `${language}-managed-ready`, rail);
  await page.locator(".local-models-library > summary").click();
  await expect(
    page
      .locator('[data-usage="local-models"]')
      .getByRole("button", { name: ru ? "Скачать" : "Download", exact: true })
      .first(),
  ).toBeEnabled();
  await page.locator(".local-models-library > summary").click();
  if (ru && page.viewportSize()?.width === 390) {
    await engine
      .getByText("Хранилище и удаление Ollama", { exact: true })
      .click();
    await expect(engine.locator(".local-models-storage code")).toBeVisible();
    await expect(engine.locator(".local-models-storage code")).toHaveText(
      "/home/owner/.local/share/ade/runtimes/ollama",
    );
    await page.evaluate(() =>
      dispatchEvent(new Event("ade-fixture-stage-update")),
    );
    const activate = engine.getByRole("button", {
      name: "Запустить новую версию",
      exact: true,
    });
    await activate.click();
    await expect(activate).toHaveCount(0);
    await expect(engine.getByRole("alert")).toContainText(
      "Новая версия не запустилась. Снова работает предыдущая версия 0.40.22.",
    );
  }
}

const gib = 1024 ** 3;

type Fit = "fits" | "tight" | "unknown" | "insufficient";
const rank: Record<Fit, number> = {
  insufficient: 0,
  unknown: 1,
  tight: 2,
  fits: 3,
};

/** The reviewed fit of each model from its placements, in profile order. */
function estimates(
  placements: Record<string, Fit[]>,
): NonNullable<View["reviewed_fit"]> {
  return Object.fromEntries(
    Object.entries(placements).map(([name, each]) => [
      name,
      {
        fit: each.reduce<Fit>(
          (best, next) => (rank[next] > rank[best] ? next : best),
          "insufficient",
        ),
        placements: each,
      },
    ]),
  );
}

const servers = {
  "DeepSeek-V4.1-Flash-1214": ["insufficient"],
  "GLM-5.3-Flash": ["insufficient"],
} satisfies Record<string, Fit[]>;

/** A 24 GB card with 20 GB free. */
const roomy = estimates({
  "Qwen4-35B-A3B": ["insufficient", "insufficient"],
  "Qwen3.8-27B": ["tight"],
  "Inkling-2-Mini": ["tight", "unknown"],
  "Apriel-Agent-26B-A4B-Preview": ["insufficient"],
  "Qwen-AgentWorld-35B-A3B": ["insufficient"],
  "Ornith-1.5-35B-A3B": ["insufficient"],
  "Gemma 4 E4B": ["fits", "insufficient", "unknown"],
  "Gemma 4 12B": ["fits", "unknown"],
  "Gemma 4 26B-A4B": ["tight"],
  "Devstral Small 2": ["tight"],
  "gpt-oss-20b": ["tight", "unknown"],
  "gpt-oss-120b": ["insufficient"],
  "GLM-4.7-Flash": ["tight"],
  "Qwen3.6-35B-A3B": ["insufficient"],
  ...servers,
});

/** The same card with 5.5 GB free. */
const busy = estimates({
  "Qwen4-35B-A3B": ["insufficient", "insufficient"],
  "Qwen3.8-27B": ["insufficient"],
  "Inkling-2-Mini": ["insufficient", "unknown"],
  "Apriel-Agent-26B-A4B-Preview": ["insufficient"],
  "Qwen-AgentWorld-35B-A3B": ["insufficient"],
  "Ornith-1.5-35B-A3B": ["insufficient"],
  "Gemma 4 E4B": ["tight", "insufficient", "unknown"],
  "Gemma 4 12B": ["insufficient", "unknown"],
  "Gemma 4 26B-A4B": ["insufficient"],
  "Devstral Small 2": ["insufficient"],
  "gpt-oss-20b": ["insufficient", "unknown"],
  "gpt-oss-120b": ["insufficient"],
  "GLM-4.7-Flash": ["insufficient"],
  "Qwen3.6-35B-A3B": ["insufficient"],
  ...servers,
});

const computers = [
  {
    name: "recommended",
    free: 20 * gib,
    fit: roomy,
    shown: ["Qwen3.8-27B", "Inkling-2-Mini", "Gemma 4 E4B"],
    recommended: "Gemma 4 E4B",
  },
  {
    name: "none-recommended",
    free: 5.5 * gib,
    fit: busy,
    shown: ["Gemma 4 E4B", "Qwen4-35B-A3B", "Qwen3.8-27B"],
    recommended: null,
  },
] as const;

for (const computer of computers) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 800, height: 600 },
    { width: 1440, height: 900 },
  ] as const) {
    test(`model order screenshot, ${computer.name}, at ${String(viewport.width)}px`, async ({
      page,
    }, info) => {
      await page.setViewportSize(viewport);
      await addCoreBridge(page, bridge, {
        catalogue,
        reviewedCatalogue,
        licenceExclusions,
        reviewedHardware: {
          vram_available_bytes: computer.free,
          gpu_memory: [
            { total_bytes: 24 * gib, available_bytes: computer.free },
          ],
          reviewed_fit: computer.fit,
        },
      });
      await page.goto("/?section=local-models");
      const catalogueRegion = page.getByRole("region", {
        name: "Каталог моделей",
        exact: true,
      });
      const summaries = catalogueRegion.locator("#reviewed-model-list summary");
      await expect(summaries.locator("strong")).toHaveText([...computer.shown]);
      const marks = catalogueRegion.locator("[data-recommended]");
      if (computer.recommended) {
        await expect(marks).toHaveCount(1);
        await expect(
          summaries
            .filter({ hasText: computer.recommended })
            .locator("[data-recommended]"),
        ).toHaveText("Рекомендуем для этого компьютера");
      } else {
        await expect(marks).toHaveCount(0);
      }
      await expect(
        catalogueRegion.getByText(
          "Первыми идут модели, которые помещаются в память этого компьютера.",
        ),
      ).toBeVisible();
      await capture(page, info, `model-order-${computer.name}`);
    });
  }
}

export {
  sizes,
  llamaFixture,
  expectRailLabel,
  checkCatalogue,
  checkResources,
  captureManaged,
};
