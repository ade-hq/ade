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
  await capture(page, info, english ? "en-resources" : "ru-resources", name);
  await page.goto("/?section=limits&by=project");
  await expect(
    page
      .getByRole("group", {
        name: english ? "Breakdown" : "Разбивка",
      })
      .getByRole("button", {
        name: english ? "By model" : "По моделям",
        exact: true,
      }),
  ).toBeVisible();
  await capture(
    page,
    info,
    english ? "en-spend-details" : "ru-spend-details",
    english ? "Limits" : "Лимиты",
  );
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

test(
  "Local models shows a failed first load above Simple engines",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize(sizes[0]);
    await addCoreBridge(page, bridge, {
      catalogue,
      reviewedCatalogue,
      licenceExclusions,
      failFirstLoad: true,
    });
    await page.goto("/?section=local-models");
    const pageBody = page.locator('[data-usage="local-models"]');
    const error = pageBody.locator(".usage-head + [role=alert]");
    await expect(error).toBeVisible();
    await expect(error).toContainText("First refresh rejected in fixture");
    const engines = pageBody.locator(".local-models-engines");
    await expect(engines).toHaveJSProperty("open", false);
    await engines.locator(":scope > summary").click();
    await engines.getByRole("button", { name: "Проверить снова" }).click();
    await expect(error).toHaveCount(0);
    await expect(
      pageBody.getByRole("region", { name: "Каталог моделей" }),
    ).toBeVisible();
  },
);

test(
  "Simple engines opens for an install started before visiting Local models",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize(sizes[0]);
    await addCoreBridge(page, bridge, {
      catalogue,
      reviewedCatalogue,
      licenceExclusions,
      activeInstall: {
        phase: "downloading",
        downloaded_bytes: 764_000_000,
        total_bytes: 1_681_162_041,
        failure: null,
      },
    });
    await page.goto("/?section=local-models");
    const engines = page.locator(".local-models-engines");
    await expect(engines).toHaveJSProperty("open", true);
    await expect(engines.getByRole("progressbar")).toBeVisible();
    await engines.getByRole("button", { name: "Отмена", exact: true }).click();
    await expect(engines).toHaveJSProperty("open", false);
  },
);

test(
  "Stop ends the start of a local model when the core can do it",
  { tag: "@chromium" },
  async ({ page }) => {
    const model = "Qwen4-35B-A3B";
    await page.setViewportSize(sizes[0]);
    await addCoreBridge(page, bridge, {
      catalogue,
      reviewedCatalogue,
      licenceExclusions,
      llama: llamaFixture(),
      startingModel: model,
    });
    await page.goto("/?section=local-models");
    const ollama = page.getByRole("region", {
      name: "Ollama под управлением adehq",
    });
    const engine = page.getByRole("region", { name: "llama-server" });
    const row = page.getByRole("group", { name: model, exact: true });
    const stop = page.getByRole("button", { name: /^Остановить/ });
    await expect(ollama.getByRole("status")).toContainText("Запускаем Ollama…");
    await expect(engine.getByRole("status")).toHaveText("Запуск модели…");
    // An older core answers a stop during a start with a refusal, and sends no field.
    await expect(stop).toHaveCount(0);

    await page.evaluate(() =>
      dispatchEvent(new Event("ade-fixture-start-can-stop")),
    );
    await expect(stop).toHaveText([
      "Остановить",
      "Остановить модель",
      "Остановить Ollama",
    ]);
    await expect(row.getByRole("status")).toHaveText("Запуск модели…");
    await row.getByRole("button", { name: "Остановить", exact: true }).click();
    await expect(engine.getByRole("status")).toHaveText("Движок установлен");
    await ollama
      .getByRole("button", { name: "Остановить Ollama", exact: true })
      .click();
    // With nothing left to watch the block folds, as after an ordinary stop.
    const engines = page.locator(".local-models-engines");
    await expect(engines).toHaveJSProperty("open", false);
    await engines.locator(":scope > summary").click();
    await expect(ollama.getByRole("status")).toHaveText("Готова к запуску");
    await expect(
      row.getByRole("button", { name: "Запустить модель", exact: true }),
    ).toBeEnabled();
    await expect(
      page.locator('[data-usage="local-models"]').getByRole("alert"),
    ).toHaveCount(0);
  },
);

test("reviewed catalogue explains fit on two GPUs in vendor units", async ({
  page,
}, info) => {
  await page.setViewportSize(sizes[0]);
  await addCoreBridge(page, bridge, {
    catalogue,
    reviewedCatalogue,
    licenceExclusions,
    reviewedHardware: {
      vram_available_bytes: 25_556_414_464,
      gpu_memory: [
        { total_bytes: 25_753_026_560, available_bytes: 25_556_414_464 },
        { total_bytes: 25_753_026_560, available_bytes: 22_979_166_208 },
      ],
      reviewed_fit: {
        "Qwen4-35B-A3B": {
          fit: "tight",
          placements: ["tight", "insufficient"],
        },
        "Qwen3.8-27B": { fit: "fits", placements: ["fits"] },
        "Inkling-2-Mini": { fit: "fits", placements: ["fits", "unknown"] },
      },
    },
  });
  await page.goto("/?section=local-models");
  const catalogueRegion = page.getByRole("region", { name: "Каталог моделей" });
  await expect(
    catalogueRegion.getByText("GPU 1 · свободно 23,8 ГБ из 24 ГБ"),
  ).toBeVisible();
  await expect(
    catalogueRegion.getByText("GPU 2 · свободно 21,4 ГБ из 24 ГБ"),
  ).toBeVisible();
  const summaries = catalogueRegion.locator("#reviewed-model-list summary");
  const first = summaries.first();
  await expect(first.locator('[data-memory-fit="tight"]')).toHaveText(
    "Впритык",
  );
  await expect(summaries.nth(1).locator('[data-memory-fit="fits"]')).toHaveText(
    "Подходит этому компьютеру",
  );
  await first.click();
  const placements = catalogueRegion.locator(
    ".local-models-review-detail:visible [data-memory-fit]",
  );
  await expect(placements).toHaveText(["Впритык", "Не хватит видеопамяти"]);
  await capture(page, info, "ru-two-gpus");
});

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
    await page.goto("/?section=resources&view=models");
    await checkResources(page, info, false);
    await addCoreBridge(page, bridge, {
      catalogue,
      reviewedCatalogue,
      licenceExclusions,
    });
    await page.goto("/?section=resources&view=models");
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
    await checkCatalogue(page, info, false);
    await pageBody.locator(".local-models-engines > summary").click();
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
    const modelList = pageBody.getByRole("region", {
      name: "Библиотека Ollama",
    });
    await expect(modelList).toBeHidden();
    await pageBody.locator(".local-models-library > summary").click();
    const row = (tag: string) =>
      modelList.getByRole("listitem").filter({
        has: page.getByRole("link", { name: tag, exact: true }),
      });
    const download = (tag: string) =>
      row(tag).getByRole("button", { name: "Скачать", exact: true });
    await expect(modelList.getByText("Свободно ОЗУ · 6,4 ГБ")).toBeVisible();
    await expect(
      modelList.getByText("Свободно видеопамяти · 5,0 ГБ", { exact: true }),
    ).toBeVisible();
    await expect(row("qwen3:4b").getByText("Подойдёт")).toBeVisible();
    await expect(row("qwen2.5-coder:7b").getByText("Впритык")).toBeVisible();
    await expect(row("qwen3:8b").getByText("Не хватит памяти")).toBeVisible();
    await expect(
      row("qwen3:8b").getByText("Около 7 ГБ ОЗУ или 6,5 ГБ видеопамяти", {
        exact: true,
      }),
    ).toBeVisible();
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
    await page.goto("/?section=resources&view=models");
    await checkResources(page, info, true);
    await addCoreBridge(page, bridge, {
      catalogue,
      reviewedCatalogue,
      licenceExclusions,
    });
    await page.goto("/?section=local-models");
    const pageBody = page.locator('[data-section="local-models"]');
    await expect(
      pageBody.getByRole("heading", { level: 2, name: "Local models" }),
    ).toBeVisible();
    await checkCatalogue(page, info, true);
    await pageBody.locator(".local-models-engines > summary").click();
    await expect(
      pageBody.getByRole("region", { name: "Simple engines", exact: true }),
    ).toBeVisible();
    await expect(pageBody.getByText("Ollama isn’t running")).toBeVisible();
    await pageBody.getByRole("button", { name: "Check again" }).click();
    await pageBody
      .getByRole("button", { name: "Connect", exact: true })
      .click();
    await expect(
      pageBody.getByRole("region", { name: "Installed models" }),
    ).toContainText("smollm2:135m");
    const library = pageBody.getByRole("region", { name: "Ollama library" });
    await expect(library).toBeHidden();
    await pageBody.locator(".local-models-library > summary").click();
    await expect(library).toBeVisible();
    await expect(
      library.getByText("Available GPU memory · 5.0 GB", { exact: true }),
    ).toBeVisible();
    await expect(
      library
        .getByRole("listitem")
        .filter({
          has: page.getByRole("link", { name: "qwen3:8b", exact: true }),
        })
        .getByText("About 7 GB of RAM or 6.5 GB of GPU memory", {
          exact: true,
        }),
    ).toBeVisible();
    await capture(page, info, "en-connected", "Local models");
  });
  for (const language of ["ru", "en"] as const) {
    test(`Managed Ollama in ${language} at ${viewport.width}px`, async ({
      page,
    }, info) => {
      await page.setViewportSize(viewport);
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await addCoreBridge(page, bridge, {
        catalogue,
        reviewedCatalogue,
        licenceExclusions,
      });
      await page.goto("/?section=local-models");
      await captureManaged(page, info, language);
    });
  }
}

for (const viewport of sizes) {
  for (const language of ["ru", "en"] as const) {
    test(`Model row installs its engine in ${language} at ${viewport.width}px`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const rail = ru ? "Локальные модели" : "Local models";
      const model = "Qwen3.8-27B";
      await page.setViewportSize(viewport);
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await addCoreBridge(page, bridge, {
        catalogue,
        reviewedCatalogue,
        licenceExclusions,
        llama: llamaFixture(),
      });
      await page.goto("/?section=local-models");
      const row = page
        .locator("#reviewed-model-list > li")
        .filter({ hasText: model });
      const actions = row.getByRole("group", { name: model });
      const otherDownload = page
        .locator("#reviewed-model-list > li")
        .filter({ hasText: "Qwen4-35B-A3B" })
        .getByRole("button", { name: ru ? /^Скачать/ : /^Download/ });
      const engines = page.locator(".local-models-engines");
      const total = ru ? "19,4 ГБ" : "19.4 GB";
      const download = row.getByRole("button", {
        name: `${ru ? "Скачать" : "Download"} · ${total}`,
        exact: true,
      });
      await expect(download).toBeEnabled();
      await expect(download).not.toHaveClass(/\bprimary\b/);
      await expect(row.locator("summary [data-memory-fit]")).toHaveText(
        ru ? "Не хватит видеопамяти" : "Not enough video memory",
      );
      expect(
        await download.evaluate((el) => el.scrollWidth <= el.clientWidth),
      ).toBe(true);
      await expect(engines).toHaveJSProperty("open", false);
      const captureRow = (state: string) =>
        capture(
          page,
          info,
          `${language}-model-engine-${state}`,
          rail,
          row,
          viewport.width !== 390,
        );
      await captureRow("vram-warning");
      const secondaryBackground = await download.evaluate(
        (button) => getComputedStyle(button).backgroundColor,
      );
      const expectActiveDownloadFocus = async () => {
        await expect(actions).toBeFocused();
        await expect(actions).toHaveCSS("outline-style", "solid");
        await expect(otherDownload).not.toBeFocused();
        await expect(otherDownload).toBeDisabled();
        await expect(otherDownload).toHaveCSS(
          "background-color",
          secondaryBackground,
        );
      };

      const dialog = row.getByRole("dialog", {
        name: ru ? `Скачать ${model}?` : `Download ${model}?`,
      });
      const decline = dialog.getByRole("button", {
        name: ru ? "Отмена" : "Cancel",
      });
      const proceed = dialog.getByRole("button", {
        name: ru ? `Всё равно скачать ${total}` : `Download ${total} anyway`,
        exact: true,
      });
      await otherDownload.focus();
      await expect(otherDownload).toBeFocused();
      await download.click();
      await expect(dialog).toBeVisible();
      await expect(decline).toBeFocused();
      await expect(dialog).toHaveAccessibleDescription(
        ru
          ? "Для этой модели не хватит видеопамяти. Она может работать медленно на процессоре или не запуститься."
          : "There isn’t enough GPU memory for this model. It may run slowly on the CPU or fail to start.",
      );
      await shot(page, {
        path: info.outputPath(
          `${info.project.name}-${viewport.width}-local-models-${language}-vram-confirm.png`,
        ),
        animations: "disabled",
      });
      await decline.click();
      await expect(dialog).toBeHidden();
      await expect(download).toBeFocused();
      await expect(row.getByRole("progressbar")).toHaveCount(0);
      await download.click();
      await proceed.click();

      const progress = row.getByRole("progressbar");
      await expect(row.getByRole("status")).toHaveText(
        ru ? "Скачивание движка…" : "Downloading engine…",
      );
      await expect(page.getByRole("progressbar")).toHaveCount(1);
      await expect(progress).toHaveAttribute("max", "28895798");
      await expect(progress).toHaveAttribute("value", "12500000");
      await expectActiveDownloadFocus();
      await expect(
        row.getByText(
          ru
            ? `Движок: 12,5 МБ из 28,9 МБ · Затем модель: 19,4 ГБ · Всего: ${total}`
            : `Engine: 12.5 MB of 28.9 MB · Model next: 19.4 GB · Total: ${total}`,
          { exact: true },
        ),
      ).toBeVisible();
      await captureRow("engine-progress");
      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-model-engine-error")),
      );
      const alert = row.getByRole("alert");
      await expect(alert).toHaveText(
        ru
          ? "Файл движка скачался с ошибкой. Движок не установлен."
          : "The engine file downloaded incorrectly. The engine wasn’t installed.",
      );
      const retry = row.getByRole("button", {
        name: ru ? "Повторить установку" : "Retry installation",
        exact: true,
      });
      await expect(retry).toBeEnabled();
      const reasonAboveRetry = async () => {
        const reason = await alert.boundingBox();
        const button = await retry.boundingBox();
        expect(reason!.y + reason!.height).toBeLessThanOrEqual(button!.y);
      };
      await reasonAboveRetry();
      await captureRow("engine-failure");

      await retry.click();
      await proceed.click();
      await expect(alert).toHaveCount(0);
      await expect(progress).toHaveAttribute("value", "12500000");
      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-model-engine-ready")),
      );
      await expect(progress).toHaveAttribute("max", "19403678976");
      await expect(progress).toHaveAttribute("value", "510000000");
      await expect(row.getByRole("status")).toHaveText(
        ru ? "Скачивание модели…" : "Downloading model…",
      );
      await expectActiveDownloadFocus();
      await expect(
        row.getByText(
          ru
            ? `Модель: 510 МБ из 19,4 ГБ · Всего: ${total}`
            : `Model: 510 MB of 19.4 GB · Total: ${total}`,
          { exact: true },
        ),
      ).toBeVisible();
      await expect(engines).toHaveJSProperty("open", false);
      await captureRow("model-progress");

      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-model-download-error")),
      );
      await expect(alert).toHaveText(
        ru
          ? "Файл модели скачался с ошибкой. Модель не установлена."
          : "The model file downloaded incorrectly. The model wasn’t installed.",
      );
      await expect(retry).toBeEnabled();
      await reasonAboveRetry();
      await captureRow("model-failure");
      await retry.click();
      await proceed.click();
      await expect(alert).toHaveCount(0);
      await expect(row.getByRole("status")).toHaveText(
        ru ? "Скачивание модели…" : "Downloading model…",
      );
      await expect(progress).toHaveAttribute("value", "510000000");

      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-llama-download-ready")),
      );
      await expect(
        row.getByRole("button", {
          name: ru ? "Запустить модель" : "Run model",
          exact: true,
        }),
      ).toBeEnabled();
      await captureRow("ready");
    });

    test(`Managed llama-server in ${language} at ${viewport.width}px`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const rail = ru ? "Локальные модели" : "Local models";
      const model = "Qwen4-35B-A3B";
      await page.setViewportSize(viewport);
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await addCoreBridge(page, bridge, {
        catalogue,
        reviewedCatalogue,
        licenceExclusions,
        llama: llamaFixture(),
        reviewedHardware: {
          vram_available_bytes: 25_556_414_464,
          gpu_memory: [
            { total_bytes: 25_753_026_560, available_bytes: 25_556_414_464 },
            { total_bytes: 25_753_026_560, available_bytes: 24_078_293_248 },
          ],
          reviewed_fit: {
            [model]: { fit: "tight", placements: ["tight", "insufficient"] },
            "Qwen3.8-27B": { fit: "fits", placements: ["fits"] },
            "Inkling-2-Mini": { fit: "fits", placements: ["fits", "unknown"] },
          },
        },
      });
      await page.goto("/?section=local-models");

      const catalog = page.getByRole("region", {
        name: ru ? "Каталог моделей" : "Model catalogue",
        exact: true,
      });
      const entries = catalog.locator("#reviewed-model-list > li");
      await expect(
        entries
          .filter({ hasText: "Qwen3.8-27B" })
          .locator("summary [data-memory-fit]"),
      ).toHaveText(ru ? "Подходит этому компьютеру" : "Fits this computer");
      await expect(
        catalog.getByText(
          ru
            ? "Свободно на диске для моделей · 214,7 ГБ"
            : "Free disk for models · 214.7 GB",
          { exact: true },
        ),
      ).toBeVisible();

      const engines = page.getByRole("region", {
        name: ru ? "Простые движки" : "Simple engines",
      });
      const engine = engines.getByRole("region", { name: "llama-server" });
      const install = engine.getByRole("button", {
        name: ru ? /^Установить llama-server/ : /^Install llama-server/,
      });
      await page.locator(".local-models-engines > summary").click();
      await install.click();
      await expect(engine.getByRole("progressbar")).toHaveAttribute(
        "value",
        "12500000",
      );
      // A focused mobile viewport keeps the sticky header at the top of the image.
      const fullPage = viewport.width !== 390;
      await capture(
        page,
        info,
        `${language}-llama-install`,
        rail,
        engine,
        fullPage,
      );
      await engine
        .getByRole("button", { name: ru ? "Отмена" : "Cancel", exact: true })
        .click();
      await expect(engine.getByRole("progressbar")).toHaveCount(0);
      await install.click();
      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-llama-install-error")),
      );
      await expect(engine.getByRole("alert")).toContainText(
        ru
          ? "Файл движка скачался с ошибкой. Движок не установлен."
          : "The engine file downloaded incorrectly. The engine wasn’t installed.",
      );
      const retry = engine.getByRole("button", {
        name: ru ? "Повторить установку" : "Retry installation",
        exact: true,
      });
      await expect(retry).toBeVisible();
      await capture(
        page,
        info,
        `${language}-llama-failure`,
        rail,
        engine,
        fullPage,
      );
      await retry.click();
      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-llama-install-ready")),
      );
      await expect(engine.getByRole("status")).toHaveText(
        ru ? "Движок установлен" : "Engine installed",
      );

      await expect(page.locator(".local-models-library")).toHaveCount(0);
      const reviewed = entries.filter({ hasText: model });
      const download = reviewed.getByRole("button", {
        name: ru ? "Скачать · 32,9 ГБ" : "Download · 32.9 GB",
        exact: true,
      });
      await download.click();
      await expect(reviewed.getByRole("progressbar")).toBeVisible();
      await reviewed
        .getByRole("button", { name: ru ? "Отмена" : "Cancel", exact: true })
        .click();
      await expect(reviewed.getByRole("progressbar")).toHaveCount(0);
      await download.click();
      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-llama-download-ready")),
      );
      await reviewed
        .getByRole("button", {
          name: ru ? "Запустить модель" : "Run model",
          exact: true,
        })
        .click();
      await expect(engine.getByRole("status")).toHaveText(
        ru ? "Модель запущена" : "Running",
      );
      await expect(reviewed.locator("[data-connected]")).toBeVisible();
      await expect(
        reviewed.getByText("GPU 1 + GPU 2", { exact: true }),
      ).toBeVisible();
      await expect(
        reviewed.getByText("http://127.0.0.1:48123/v1", { exact: true }),
      ).toBeVisible();
      await capture(page, info, `${language}-llama-ready`, rail);
      await catalog
        .getByRole("button", {
          name: ru ? /^Показать все модели/ : /^Show all/,
        })
        .click();
      await expect(
        entries.filter({ hasText: "qwen2.5-coder:7b" }),
      ).toBeVisible();
      await reviewed
        .getByRole("button", { name: ru ? "Остановить" : "Stop", exact: true })
        .click();
      await expect(engine.getByRole("status")).toHaveText(
        ru ? "Движок установлен" : "Engine installed",
      );
    });
  }
}
