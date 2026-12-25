// ADE-24: the Engines block of Local models on fixture snapshots
// (local-engines.md 2.1 to 2.4 and 7). Core sends no engine rows yet, so the
// fake core below answers with one of five snapshots, chosen by the `engines`
// query parameter of the page address: Linux today with Ollama under adehq
// installed and stopped, Windows with a second backend installing, Linux with
// recorded GPU evidence, Windows with a second backend staged after a failed
// start, Linux with a choice of models while another row installs, and an
// older core without `engines`.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { ru } from "../src/i18n/ru";
import type { Args, Result } from "../src/ipc/wire";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type View = Result<"local_models.get">;
type Row = NonNullable<View["engines"]>[number];
type Device = NonNullable<View["devices"]>[number];
type Scenario =
  | "linux"
  | "windows"
  | "verified"
  | "staged"
  | "choice"
  | "firstGpuStart"
  | "vllmInstall"
  | "vllmShortage"
  | "vllmUnpacking"
  | "vllmNoModel"
  | "vllmOneModel"
  | "vllmRefused"
  | "older";

const reviewedCatalogue = JSON.parse(
  readFileSync(
    new URL(
      "../../crates/ade-core/src/local_models/reviewed-catalogue.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as NonNullable<View["reviewed_catalogue"]>;

const sizes = [
  { width: 390, height: 844 },
  { width: 1024, height: 900 },
  { width: 1200, height: 900 },
  { width: 1440, height: 900 },
] as const;

const gib = 1024 ** 3;
const radeon = "pci:0000:03:00.0";
const secondRadeon = "pci:0000:04:00.0";

function radeonCard(id: string): Device {
  return {
    id,
    backends: ["rocm", "hip", "vulkan"],
    name: "AMD Radeon RX 7900 XTX",
    total_bytes: 24 * gib,
    available_bytes: 22 * gib,
    unified: false,
  };
}

function row(overrides: Partial<Row> & Pick<Row, "engine">): Row {
  return {
    platform: "linux-x86_64",
    backend: null,
    install: "not_installed",
    version: null,
    process: "stopped",
    cpu_fallback: false,
    gpu: "none",
    refusal: null,
    ...overrides,
  };
}

/** The rows of local-engines.md 3 for Linux x86-64, in its order. */
function linuxRows(): Row[] {
  return [
    row({
      engine: "vllm",
      backend: "rocm",
      cpu_fallback: true,
      gpu: "verification_pending",
    }),
    row({ engine: "strata", backend: "hip", gpu: "verification_pending" }),
    row({
      engine: "llama_server",
      backend: "vulkan",
      cpu_fallback: true,
      gpu: "verification_pending",
      install: "installed",
      version: "b13361",
    }),
    row({
      engine: "ollama",
      backend: "cpu",
      cpu_fallback: true,
      install: "installed",
      version: "0.40.22",
    }),
  ];
}

/** Ollama under adehq, installed and stopped. */
function managedOllama(): NonNullable<View["managed"]> {
  return {
    pin_version: "0.40.22",
    download_bytes: 1_800_000_000,
    installed_version: "0.40.22",
    staged_version: null,
    can_install: true,
    can_rollback: false,
    process: { state: "stopped" },
    transition: null,
    install: null,
    failure: null,
  };
}

/** Linux with an empty vLLM slot, as core reports it with the pinned list. */
function vllmRows(vllm: Partial<Row>): Row[] {
  return [
    row({
      engine: "vllm",
      backend: "rocm",
      gpu: "verification_pending",
      ...vllm,
    }),
    row({ engine: "strata", backend: "hip", gpu: "verification_pending" }),
    row({
      engine: "llama_server",
      backend: "vulkan",
      cpu_fallback: true,
      gpu: "verification_pending",
    }),
  ];
}

/** What an RX 7900 XTX (gfx1100) takes of the pinned vLLM files. */
const vllmDownload = {
  download_bytes: 3_206_716_301,
  installed_bytes: 11_829_678_080,
};
const vllmShortage = {
  code: "disk_shortage",
  required: vllmDownload.download_bytes + vllmDownload.installed_bytes,
  available: 11_000_000_000,
} as const;

const scenarios: Record<
  Exclude<Scenario, "older">,
  Pick<View, "engines" | "devices" | "managed" | "using_managed">
> = {
  firstGpuStart: {
    engines: [
      row({
        engine: "vllm",
        backend: "rocm",
        gpu: "verification_pending",
        install: "staged",
      }),
    ],
    devices: [radeonCard(radeon)],
  },
  vllmInstall: {
    engines: vllmRows({ download: vllmDownload }),
    devices: [radeonCard(radeon)],
  },
  vllmShortage: {
    engines: vllmRows({
      download: vllmDownload,
      progress: {
        phase: "failed",
        downloaded_bytes: 0,
        total_bytes: vllmDownload.download_bytes,
        failure: vllmShortage,
      },
      failure: vllmShortage,
    }),
    devices: [radeonCard(radeon)],
  },
  // Every file is downloaded, and core unpacks them.
  vllmUnpacking: {
    engines: vllmRows({
      install: "installing",
      progress: {
        phase: "extracting",
        downloaded_bytes: vllmDownload.download_bytes,
        total_bytes: vllmDownload.download_bytes,
        failure: null,
      },
    }),
    devices: [radeonCard(radeon)],
  },
  // A build with no model on the disk, and with one of the catalogue's three.
  vllmNoModel: {
    engines: vllmRows({
      install: "staged",
      version: "0.34.0+rocm100",
      startable_models: [],
    }),
    devices: [radeonCard(radeon)],
  },
  vllmOneModel: {
    engines: vllmRows({
      install: "staged",
      version: "0.34.0+rocm100",
      startable_models: ["gpt-oss-20b"],
    }),
    devices: [radeonCard(radeon)],
  },
  // A card that the pinned list does not cover.
  vllmRefused: {
    engines: vllmRows({ refusal: { code: "unsupported_card" } }),
    devices: [
      {
        ...radeonCard(radeon),
        name: "AMD Radeon RX 6900 XT",
        total_bytes: 16 * gib,
        available_bytes: 15 * gib,
      },
    ],
  },
  // Ollama under adehq is installed and stopped, as its row says, so the page
  // shows it once, in its own block (ADE-24).
  linux: {
    engines: linuxRows(),
    devices: [radeonCard(radeon)],
    managed: managedOllama(),
    using_managed: true,
  },
  windows: {
    engines: [
      row({
        engine: "vllm",
        platform: "windows-x86_64",
        refusal: { code: "unsupported_system" },
      }),
      row({
        engine: "strata",
        platform: "windows-x86_64",
        backend: "hip",
        gpu: "verification_pending",
        install: "installed",
        version: "0.3.1",
      }),
      // A second backend of the same engine installs while the first build
      // stays active: the row shows its own install and progress, and the
      // version stays on the active row.
      row({
        engine: "strata",
        platform: "windows-x86_64",
        backend: "cuda13",
        gpu: "verification_pending",
        install: "installing",
        progress: {
          phase: "downloading",
          downloaded_bytes: 610_000_000,
          total_bytes: 2_440_000_000,
          failure: null,
        },
      }),
      row({
        engine: "llama_server",
        platform: "windows-x86_64",
        backend: "cpu",
        cpu_fallback: true,
      }),
      row({
        engine: "ollama",
        platform: "windows-x86_64",
        backend: "cpu",
        cpu_fallback: true,
        refusal: { code: "no_package" },
      }),
    ],
    devices: [
      {
        id: "pci:0000:01:00.0",
        backends: ["cuda13"],
        name: "NVIDIA GeForce RTX 5090",
        total_bytes: 32 * gib,
        available_bytes: null,
        unified: false,
      },
    ],
  },
  verified: {
    engines: [
      row({
        engine: "vllm",
        backend: "rocm",
        cpu_fallback: true,
        gpu: "verified",
        install: "installed",
        version: "0.14.1",
        process: "running",
        model: "gpt-oss-20b",
        placement: {
          requested: { devices: [radeon, secondRadeon], tensor_parallel: 2 },
          effective: { devices: [radeon], tensor_parallel: 1 },
          refusal: null,
        },
      }),
      row({ engine: "strata", backend: "hip", gpu: "verified" }),
      ...linuxRows().slice(2),
    ],
    devices: [radeonCard(radeon), radeonCard(secondRadeon)],
  },
  // The HIP build is active and running; the CUDA 13 build of the same engine
  // is staged and carries its own failure. Each row shows its own install,
  // and the version and process belong to the active row only.
  staged: {
    engines: [
      row({
        engine: "strata",
        platform: "windows-x86_64",
        backend: "hip",
        gpu: "verified",
        install: "installed",
        version: "0.3.1",
        process: "running",
      }),
      row({
        engine: "strata",
        platform: "windows-x86_64",
        backend: "cuda13",
        gpu: "verification_pending",
        install: "staged",
        failure: { code: "readiness" },
      }),
    ],
    devices: [radeonCard(radeon)],
  },
  // vLLM is installed and verified on the card, so it offers a run with a
  // choice of models, while Strata installs and keeps the page polling; the
  // first start of Ollama under adehq failed.
  choice: {
    engines: [
      row({
        engine: "vllm",
        backend: "rocm",
        cpu_fallback: true,
        gpu: "verified",
        install: "installed",
        version: "0.14.1",
      }),
      row({
        engine: "strata",
        backend: "hip",
        gpu: "verification_pending",
        install: "installing",
        progress: {
          phase: "downloading",
          downloaded_bytes: 610_000_000,
          total_bytes: 2_440_000_000,
          failure: null,
        },
      }),
      row({
        engine: "ollama",
        backend: "cpu",
        cpu_fallback: true,
        install: "installed",
        version: "0.40.22",
        process: "failed",
      }),
    ],
    devices: [radeonCard(radeon)],
    managed: managedOllama(),
    using_managed: true,
  },
};

function bridge(
  setup: FixtureBuild & {
    reviewedCatalogue: typeof reviewedCatalogue;
    scenarios: typeof scenarios;
    /** Core answers every start of an engine with an error. */
    refuseStart?: boolean;
  },
) {
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  const started = "2026-12-24T02:00:00.000Z";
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
  const scenario = new URLSearchParams(location.search).get("engines");
  const engines =
    scenario === "linux" ||
    scenario === "windows" ||
    scenario === "verified" ||
    scenario === "staged" ||
    scenario === "firstGpuStart" ||
    scenario === "vllmInstall" ||
    scenario === "vllmShortage" ||
    scenario === "vllmUnpacking" ||
    scenario === "vllmNoModel" ||
    scenario === "vllmOneModel" ||
    scenario === "vllmRefused" ||
    scenario === "choice"
      ? setup.scenarios[scenario]
      : {};
  const local: View = {
    runtime: "ollama",
    state: "unavailable",
    version: null,
    models: [],
    ram_available_bytes: 32 * 1024 ** 3,
    vram_available_bytes: null,
    catalogue: [],
    reviewed_catalogue: setup.reviewedCatalogue,
    job: null,
    problem: null,
    ...engines,
  };
  const actions: Args<"local_models.action">[] = [];
  const reads = { count: 0 };
  Object.assign(window, { adeEngineActions: actions, adeEngineReads: reads });

  function engineRow(
    args: Extract<Args<"local_models.action">, { action: "engine" }>,
  ) {
    return local.engines?.find(
      (row) => row.engine === args.engine && row.backend === args.backend,
    );
  }

  function modelAction(args: Args<"local_models.action">): View {
    actions.push(args);
    if (args.action !== "engine") return local;
    const target = engineRow(args);
    if (!target) return local;
    switch (args.command.kind) {
      case "install":
        target.install = "installing";
        target.progress = {
          phase: "downloading",
          downloaded_bytes: 1_200_000_000,
          total_bytes: target.download?.download_bytes ?? 4_800_000_000,
          failure: null,
        };
        delete target.download;
        delete target.failure;
        break;
      case "start":
        // A retry starts: core drops the mark from the row while it runs.
        if (args.command.retry_failed) {
          target.transition = "starting";
          delete target.update_failed;
          break;
        }
        if (target.gpu === "verification_pending") {
          if (target.version) target.install = "staged";
          else target.process = "failed";
          target.failure = { code: "readiness" };
        }
        break;
      case "cancel_install":
        if (target.progress) target.progress.phase = "cancelling";
        break;
      case "stop":
        target.process = "stopped";
        delete target.model;
        if (target.placement) target.placement.effective = null;
        break;
    }
    return local;
  }

  // A Strata or vLLM process that was running exits.
  window.addEventListener("ade-fixture-engine-exit", () => {
    for (const target of local.engines ?? [])
      if (target.process === "running") target.process = "failed";
  });

  window.addEventListener("ade-fixture-engine-failure", () => {
    for (const target of local.engines ?? []) {
      if (target.install !== "installing" || !target.progress) continue;
      target.install = "not_installed";
      target.progress.phase = "failed";
      target.progress.failure = { code: "download" };
      target.failure = { code: "download" };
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
      reads.count += 1;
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
              const handler =
                setup.refuseStart &&
                frame.args.action === "engine" &&
                frame.args.command.kind === "start"
                  ? undefined
                  : handlers[frame.op];
              send(
                handler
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
                        code: "unsupported",
                        message: "Unsupported in this fixture",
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

const words = {
  ru: {
    page: "Локальные модели",
    title: "Движки",
    intro: "Программы, которые запускают модели на этом компьютере.",
    simple: "Простые движки",
    pending: "На этой карте ещё не проверяли",
    verified: "Проверен на видеокарте",
    cpu: "Можно запустить на процессоре",
    noCpu: "Только на видеокарте",
    cpuOnly: "Только на процессоре",
    ollama: "Ollama под управлением adehq",
    startOllama: "Запустить Ollama",
    installCpu: "Установить для процессора",
    install: "Установить",
    runGpu: "Запустить на видеокарте",
    stop: "Остановить",
    cancel: "Отменить установку",
    downloading: "Скачивание…",
    downloadFailed:
      "Не удалось скачать пакет. Проверьте подключение и повторите установку.",
    card: "AMD Radeon RX 7900 XTX · 24 ГБ",
    cards: "2 × AMD Radeon RX 7900 XTX · 24 ГБ",
    unsupported: "Для этой системы сборки нет",
    noPackage: "Проверенного пакета этой сборки пока нет",
    noBuild: "Без сборки",
    requested: "Выбрано: 2 × AMD Radeon RX 7900 XTX · частей модели: 2",
    effective: "Сейчас: AMD Radeon RX 7900 XTX",
    installed: "Установлен",
    staged: "Новая версия готова к запуску",
    running: "Работает",
    version: "Версия 0.3.1",
    readinessFailed: "Движок завершил работу или не прошёл проверку запуска.",
  },
  en: {
    page: "Local models",
    title: "Engines",
    intro: "Programs that run models on this computer.",
    simple: "Simple engines",
    pending: "Not yet tested on this card",
    verified: "Verified on the GPU",
    cpu: "Can run on the CPU",
    noCpu: "GPU only",
    cpuOnly: "CPU only",
    ollama: "Ollama managed by adehq",
    startOllama: "Start Ollama",
    installCpu: "Install for the CPU",
    install: "Install",
    runGpu: "Run on the GPU",
    stop: "Stop",
    cancel: "Cancel install",
    downloading: "Downloading…",
    downloadFailed:
      "Could not download the package. Check the connection and install again.",
    card: "AMD Radeon RX 7900 XTX · 24 GB",
    cards: "2 × AMD Radeon RX 7900 XTX · 24 GB",
    unsupported: "No build for this system",
    noPackage: "No reviewed package for this build yet",
    noBuild: "No build",
    requested: "Chosen: 2 × AMD Radeon RX 7900 XTX · model parts: 2",
    effective: "Now: AMD Radeon RX 7900 XTX",
    installed: "Installed",
    staged: "New version ready to start",
    running: "Running",
    version: "Version 0.3.1",
    readinessFailed: "The engine exited or failed its start check.",
  },
} as const;

type Words = (typeof words)[keyof typeof words];

/** Installs the fake core once per page; `visit` then picks the snapshot. */
async function prepare(page: Page, english = false) {
  if (english)
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "en");
    });
  await addCoreBridge(page, bridge, { reviewedCatalogue, scenarios });
}

async function visit(page: Page, scenario: Scenario, english = false) {
  await page.goto(`/?section=local-models&engines=${scenario}`);
  const body = page.locator('[data-usage="local-models"]');
  await expect(
    body.getByRole("heading", {
      level: 2,
      name: english ? words.en.page : words.ru.page,
    }),
  ).toBeVisible();
  return body;
}

function engineRow(block: Locator, name: string) {
  return block.locator(".engines-row").filter({
    has: block.page().locator("strong", { hasText: name }),
  });
}

/** No text of the block is cut or pushed sideways at this width. */
async function wordsIntact(block: Locator) {
  const clipped = await block.evaluate((root) =>
    [root, ...root.querySelectorAll("strong, p, span, li, button")]
      .filter((element) => element.scrollWidth > element.clientWidth + 1)
      .map((element) => element.textContent),
  );
  expect(clipped, "every word of the Engines block stays visible").toEqual([]);
}

async function capture(page: Page, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    document.querySelector(".shell")?.scrollTo(0, 0);
    window.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width ?? 0;
  const path = (suffix = "") =>
    test
      .info()
      .outputPath(
        `${test.info().project.name}-${width}-engines-${name}${suffix}.png`,
      );
  await shot(page, { path: path(), fullPage: true, animations: "disabled" });
  if (width >= 1200) {
    await expect(page.locator(".sections")).toBeVisible();
  } else {
    await page.locator(".topbar-menu").click();
    await expect(page.locator("dialog.drawer[open]")).toBeVisible();
    await shot(page, { path: path("-rail"), animations: "disabled" });
    await page.keyboard.press("Escape");
  }
}

/**
 * The block itself at 1440 px: the page shot at that width ends above it
 * (ADE-24).
 */
async function captureBlock(target: Locator, name: string) {
  const width = target.page().viewportSize()?.width ?? 0;
  if (width !== 1440) return;
  await shot(target, {
    path: test
      .info()
      .outputPath(
        `${test.info().project.name}-${width}-engines-${name}-block.png`,
      ),
    animations: "disabled",
  });
}

/** The two pending rows for the PM, at the widths of the existing screen cases. */
async function capturePendingRow(target: Locator, action: "install" | "run") {
  const width = target.page().viewportSize()?.width;
  if (
    test.info().project.name !== "webkit" ||
    (width !== 390 && width !== 1440)
  )
    return;
  await shot(target, {
    path: test.info().outputPath(`${width}-pending-${action}.png`),
    animations: "disabled",
  });
  if (action !== "run" || width !== 390 || !test.info().title.includes("in ru"))
    return;
  const page = target.page();
  const body = await visit(page, "firstGpuStart");
  const block = body.getByRole("region", { name: words.ru.title, exact: true });
  const vllm = engineRow(block, "vLLM");
  await vllm.getByRole("button", { name: words.ru.runGpu }).click();
  await expect(vllm.getByRole("alert")).toBeVisible();
  await expect(vllm.locator("[data-version]")).toHaveCount(0);
  await shot(vllm, {
    path: test.info().outputPath("390-pending-failed.png"),
    animations: "disabled",
  });
  // Restore the fixture for the layout case's following download failure.
  await visit(page, "windows");
  await expect(target.getByRole("button")).toHaveText([words.ru.runGpu]);
}

/** Opens «Простые движки» and returns it. */
async function openSimple(body: Locator) {
  const simple = body.locator(".local-models-engines");
  await simple.locator(":scope > summary").click();
  return simple;
}

async function checkLinux(page: Page, body: Locator, word: Words) {
  const block = body.getByRole("region", { name: word.title, exact: true });
  await expect(block).toBeVisible();
  const rows = block.locator(":scope > .engines-rows > li");
  await expect(rows.locator("strong")).toHaveText(["Strata HIP", "vLLM ROCm"]);
  const strata = engineRow(block, "Strata");
  await expect(strata.getByText("Linux x86-64")).toBeVisible();
  await expect(strata.getByText(word.pending, { exact: true })).toBeVisible();
  await expect(strata.getByText(word.noCpu, { exact: true })).toBeVisible();
  await expect(strata.getByRole("button")).toHaveText([word.install]);
  const vllm = engineRow(block, "vLLM");
  await expect(vllm.getByText(word.pending, { exact: true })).toBeVisible();
  await expect(vllm.getByText(word.cpu, { exact: true })).toBeVisible();
  await expect(vllm.getByRole("button")).toHaveText([word.installCpu]);
  await expect(block.getByText(word.card, { exact: true })).toBeVisible();
  await wordsIntact(block);

  const simple = body.locator(".local-models-engines");
  await expect(simple.locator(":scope > summary")).toHaveText(word.simple);
  await simple.locator(":scope > summary").click();
  const simpleRows = simple.locator(".engines-simple > li");
  await expect(engineRow(simple, "llama-server Vulkan")).toBeVisible();
  await expect(simpleRows.first().getByText(word.pending)).toBeVisible();
  await expect(simpleRows.getByRole("button")).toHaveCount(0);
  await expect(simple.locator('[aria-labelledby="engines-title"]')).toHaveCount(
    0,
  );
  await capture(page, "linux");
  await captureBlock(block, "linux");
  await capturePendingRow(strata, "install");
  await captureBlock(simple, "linux-simple");
  return block;
}

for (const viewport of sizes) {
  for (const english of [false, true]) {
    const word = english ? words.en : words.ru;
    const language = english ? "en" : "ru";
    test(`Engines block in ${language} at ${viewport.width}px`, async ({
      page,
    }) => {
      await page.setViewportSize(viewport);
      await prepare(page, english);
      const body = await visit(page, "linux", english);
      await checkLinux(page, body, word);

      const windows = await visit(page, "windows", english);
      const block = windows.getByRole("region", {
        name: word.title,
        exact: true,
      });
      await expect(
        block.locator(":scope > .engines-rows > li strong"),
      ).toHaveText(["Strata HIP", "Strata CUDA 13", "vLLM"]);
      const hip = engineRow(block, "Strata HIP");
      await expect(hip.getByText("0.3.1")).toBeVisible();
      await expect(hip.getByRole("button")).toHaveText([word.runGpu]);
      const cuda = engineRow(block, "Strata CUDA 13");
      await expect(cuda.getByRole("progressbar")).toHaveAttribute(
        "value",
        "610000000",
      );
      await expect(cuda.getByRole("progressbar")).toHaveAttribute(
        "max",
        "2440000000",
      );
      await expect(cuda.getByText(word.downloading)).toBeVisible();
      await expect(cuda.getByText("0.3.1")).toHaveCount(0);
      await expect(cuda.getByRole("button")).toHaveText([word.cancel]);
      await expect(hip.getByRole("progressbar")).toHaveCount(0);
      const vllm = engineRow(block, "vLLM");
      await expect(vllm.locator("[data-refusal]")).toHaveText(word.unsupported);
      await expect(vllm.getByRole("button")).toHaveCount(0);
      await wordsIntact(block);
      await capture(page, "windows");
      await capturePendingRow(hip, "run");
      await page.evaluate(() =>
        dispatchEvent(new Event("ade-fixture-engine-failure")),
      );
      await expect(cuda.getByRole("alert")).toHaveText(word.downloadFailed);
      await expect(cuda.getByRole("progressbar")).toHaveCount(0);
      await expect(hip.getByText("0.3.1")).toBeVisible();
      await expect(hip.getByRole("alert")).toHaveCount(0);
      await windows.locator(".local-models-engines > summary").click();
      await expect(
        windows.locator(
          '.local-models-engines .engines-hosted[data-engine="ollama"] [data-refusal="no_package"]',
        ),
      ).toHaveText(word.noPackage);

      const verified = await visit(page, "verified", english);
      const accelerated = verified.getByRole("region", {
        name: word.title,
        exact: true,
      });
      const running = engineRow(accelerated, "vLLM");
      await expect(
        running.getByText(word.verified, { exact: true }),
      ).toBeVisible();
      await expect(running.locator('[data-placement="requested"]')).toHaveText(
        word.requested,
      );
      await expect(running.locator('[data-placement="effective"]')).toHaveText(
        word.effective,
      );
      await expect(running.getByRole("button")).toHaveText([word.stop]);
      await expect(
        engineRow(accelerated, "Strata").getByRole("button"),
      ).toHaveText([word.install]);
      await wordsIntact(accelerated);
      await capture(page, "verified");
      await captureBlock(accelerated, "verified");
    });
  }
}

test(
  "an install for the CPU sends the engine action of its row and shows its progress and failure",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize(sizes[0]);
    await prepare(page);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", { name: "Движки", exact: true });
    const vllm = engineRow(block, "vLLM");
    await vllm.getByRole("button", { name: words.ru.installCpu }).click();
    await expect(vllm.getByRole("progressbar")).toHaveAttribute(
      "value",
      "1200000000",
    );
    await expect(vllm.getByRole("progressbar")).toHaveAttribute(
      "max",
      "4800000000",
    );
    await expect(vllm.getByRole("button")).toHaveText([words.ru.cancel]);
    const sent = await page.evaluate(
      () =>
        (window as unknown as { adeEngineActions: unknown[] }).adeEngineActions,
    );
    expect(sent).toContainEqual({
      action: "engine",
      engine: "vllm",
      backend: "rocm",
      command: { kind: "install" },
    });
    await page.evaluate(() =>
      dispatchEvent(new Event("ade-fixture-engine-failure")),
    );
    await expect(vllm.getByRole("alert")).toHaveText(words.ru.downloadFailed);
    await expect(vllm.getByRole("button")).toHaveText([words.ru.installCpu]);
    await expect(vllm.getByRole("progressbar")).toHaveCount(0);
  },
);

test(
  "each backend row shows its own install and failure, and only the active row shows the version and process",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize(sizes[0]);
    await prepare(page);
    const body = await visit(page, "staged");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const hip = block.locator('.engines-row[data-backend="hip"]');
    const cuda = block.locator('.engines-row[data-backend="cuda13"]');
    await expect(hip.locator("[data-install]")).toHaveAttribute(
      "data-install",
      "installed",
    );
    await expect(hip.locator("[data-install]")).toHaveText(words.ru.installed);
    await expect(hip.locator("[data-version]")).toHaveText(words.ru.version);
    await expect(hip.locator("[data-process]")).toHaveAttribute(
      "data-process",
      "running",
    );
    await expect(hip.locator("[data-process]")).toHaveText(words.ru.running);
    await expect(hip.getByRole("alert")).toHaveCount(0);
    await expect(cuda.locator("[data-install]")).toHaveAttribute(
      "data-install",
      "staged",
    );
    await expect(cuda.locator("[data-install]")).toHaveText(words.ru.staged);
    await expect(cuda.locator("[data-version]")).toHaveCount(0);
    await expect(cuda.locator("[data-process]")).toHaveCount(0);
    await expect(cuda.getByRole("alert")).toHaveText(
      "Движок не запустился на этой карте. Освободите её память и повторите или попробуйте другой движок.",
    );
  },
);

test(
  "vLLM tells the size before Install, shows one progress, and a card it cannot run is sent elsewhere (ADE-808)",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person sees and presses it: WebKit runs it at night",
    },
  },
  async ({ page }) => {
    await page.setViewportSize(sizes[0]);
    await prepare(page);
    const body = await visit(page, "vllmInstall");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const vllm = engineRow(block, "vLLM");
    const install = vllm.getByRole("button", {
      name: "Установить, 3,2 ГБ",
      exact: true,
    });
    const space =
      "На диске займёт 12 ГБ, во время установки нужно 16 ГБ свободного места.";
    await expect(install).toHaveAccessibleDescription(space);
    await expect(vllm.locator(".engines-space")).toHaveText(space);
    await wordsIntact(block);
    await install.click();
    await expect(vllm.getByRole("progressbar")).toHaveAttribute(
      "max",
      "3206716301",
    );
    await expect(vllm.getByRole("button")).toHaveText([words.ru.cancel]);
    await expect(vllm.locator(".engines-space")).toHaveCount(0);
    await wordsIntact(block);

    // While the files are unpacked no byte count moves, and none is shown.
    const unpacking = engineRow(await visit(page, "vllmUnpacking"), "vLLM");
    await expect(unpacking.locator('[data-phase="extracting"]')).toHaveText(
      "Распаковка…",
    );
    await expect(unpacking.getByRole("progressbar")).not.toHaveAttribute(
      "value",
    );
    await expect(unpacking).not.toContainText("3,2 ГБ");

    // Core refuses a press with too little space before the first byte: the
    // row names what has to be free in the figure that Install names.
    const short = engineRow(await visit(page, "vllmShortage"), "vLLM");
    await expect(short.getByRole("alert")).toHaveText(
      ru.localModels.engines.diskShortage("16 ГБ", "11 ГБ"),
    );
    await expect(short.locator(".engines-space")).toHaveText(space);
    await expect(
      short.getByRole("button", { name: "Установить, 3,2 ГБ", exact: true }),
    ).toBeVisible();

    const refused = await visit(page, "vllmRefused");
    const other = engineRow(refused, "vLLM");
    await expect(other.locator("[data-refusal]")).toHaveText(
      "vLLM не поддерживает эту видеокарту. Попробуйте Strata или llama-server.",
    );
    await expect(other.getByRole("button")).toHaveCount(0);
    await expect(other.locator("[data-gpu]")).toHaveCount(0);
  },
);

test(
  "a row offers to run only a model that is on the disk, and says when there is none (ADE-808)",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person sees and presses it: WebKit runs it at night",
    },
  },
  async ({ page }) => {
    const none = await block390(page, "vllmNoModel");
    const empty = engineRow(none.block, "vLLM");
    await expect(empty.locator(".engines-no-model")).toHaveText(
      ru.localModels.engines.noModelOnDisk,
    );
    await expect(empty.getByRole("button")).toHaveCount(0);
    await expect(empty.getByRole("combobox")).toHaveCount(0);
    await wordsIntact(none.block);

    const one = engineRow(await visit(page, "vllmOneModel"), "vLLM");
    await expect(one.getByRole("combobox")).toHaveCount(0);
    await expect(one.locator(".engines-no-model")).toHaveCount(0);
    await expect(one.locator(".engines-model")).toHaveText(
      `${ru.localModels.engines.modelLabel}: gpt-oss-20b`,
    );
    await one
      .getByRole("button", { name: words.ru.runGpu, exact: true })
      .click();
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (window as unknown as { adeEngineActions: unknown[] })
              .adeEngineActions,
        ),
      )
      .toContainEqual({
        action: "engine",
        engine: "vllm",
        backend: "rocm",
        command: { kind: "start", model: "gpt-oss-20b" },
      });

    // An older core names no models: every model of the engine stays offered.
    const older = engineRow(await visit(page, "firstGpuStart"), "vLLM");
    await expect(older.getByRole("option")).toHaveCount(3);
    await expect(older.locator(".engines-model")).toHaveCount(0);
  },
);

/** The Engines block of a snapshot, in Russian at 390 px. */
async function block390(page: Page, scenario: Scenario) {
  await page.setViewportSize(sizes[0]);
  await prepare(page);
  const body = await visit(page, scenario);
  return {
    body,
    block: body.getByRole("region", { name: words.ru.title, exact: true }),
  };
}

test(
  "a failed first GPU start still offers Run on the GPU (ADE-797)",
  { tag: "@chromium" },
  async ({ page }) => {
    const { block } = await block390(page, "firstGpuStart");
    const vllm = engineRow(block, "vLLM");
    const run = vllm.getByRole("button", {
      name: words.ru.runGpu,
      exact: true,
    });
    await run.click();
    await expect(vllm.getByRole("alert")).toBeVisible();
    await expect(vllm.locator("[data-version]")).toHaveCount(0);
    await expect(run).toBeEnabled();
  },
);

test(
  "a failed new version is tried again only when nothing of its engine runs (ADE-814)",
  { tag: "@chromium" },
  async ({ page }) => {
    const engines = linuxRows().map((item) => {
      // vLLM: stopped, with the mark and nothing else left of the failure.
      if (item.engine === "vllm")
        return {
          ...item,
          cpu_fallback: false,
          install: "installed" as const,
          version: "0.34.0",
          update_failed: true,
        };
      // Strata: the previous version runs again after the failed update.
      if (item.engine === "strata")
        return {
          ...item,
          install: "staged" as const,
          version: "1.0.0",
          process: "running" as const,
          failure: { code: "readiness" as const },
          update_failed: true,
        };
      return item;
    });
    await addCoreBridge(page, bridge, {
      reviewedCatalogue,
      scenarios: { ...scenarios, linux: { ...scenarios.linux, engines } },
    });
    await page.setViewportSize(sizes[0]);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const strata = engineRow(block, "Strata");
    const vllm = engineRow(block, "vLLM");
    const retry = { name: "Попробовать новую версию", exact: true };
    for (const target of [strata, vllm])
      await expect(target.locator("[data-install]")).toHaveText(
        "Новая версия не запустилась",
      );
    await expect(vllm.getByRole("button")).toHaveText([
      words.ru.runGpu,
      retry.name,
    ]);
    await expect(strata.getByRole("button")).toHaveText([words.ru.stop]);
    await strata.getByRole("button", { name: words.ru.stop }).click();
    await expect(strata.getByRole("button", retry)).toBeVisible();

    await vllm.getByRole("button", retry).click();
    await expect(vllm.getByText("Запуск…", { exact: true })).toBeVisible();
    await expect(vllm.getByRole("button")).toHaveCount(0);
    const sent = await page.evaluate(
      () =>
        (window as unknown as { adeEngineActions: unknown[] }).adeEngineActions,
    );
    expect(
      sent.filter((action) => JSON.stringify(action).includes("retry_failed")),
    ).toEqual([
      {
        action: "engine",
        engine: "vllm",
        backend: "rocm",
        command: {
          kind: "start",
          model: "Apriel-Agent-26B-A4B-Preview",
          retry_failed: true,
        },
      },
    ]);
  },
);

test(
  "the alert of a failed update says that the previous version runs again (ADE-814)",
  { tag: "@chromium" },
  async ({ page }) => {
    const engines = linuxRows().map((item) => {
      if (item.engine !== "vllm" && item.engine !== "strata") return item;
      const running = {
        ...item,
        cpu_fallback: false,
        install: "staged" as const,
        process: "running" as const,
        update_failed: true,
      };
      // Strata names no cause of its own; vLLM names the card's memory.
      return item.engine === "strata"
        ? {
            ...running,
            version: "1.0.0",
            failure: { code: "readiness" as const },
          }
        : {
            ...running,
            version: "0.34.0",
            failure: {
              code: "gpu_memory_shortage" as const,
              device: radeon,
              required: 20 * gib,
              required_is_estimate: true,
              available: 3 * gib,
              total: 24 * gib,
            },
          };
    });
    await addCoreBridge(page, bridge, {
      reviewedCatalogue,
      scenarios: { ...scenarios, linux: { ...scenarios.linux, engines } },
    });
    await page.setViewportSize(sizes[0]);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const strata = engineRow(block, "Strata");
    await expect(strata.getByRole("alert")).toHaveText(
      "Новая версия не запустилась. Снова работает предыдущая версия 1.0.0.",
    );
    await expect(engineRow(block, "vLLM").getByRole("alert")).toHaveText(
      "Не удалось запустить: на видеокарте AMD Radeon RX 7900 XTX должно быть свободно около 20 ГБ вместе с запасом, а свободно 3 ГБ из 24 ГБ. Закройте программы, которые её занимают, или выберите модель поменьше. Снова работает предыдущая версия 0.34.0.",
    );
    // With nothing running the cause reads as before.
    await strata.getByRole("button", { name: words.ru.stop }).click();
    await expect(strata.getByRole("alert")).toHaveText(
      words.ru.readinessFailed,
    );
  },
);

test(
  "a first installation is ready to start until a start fails (ADE-814)",
  { tag: "@chromium" },
  async ({ page }) => {
    const engines = linuxRows().map((item) => {
      // Strata: nothing has been pressed yet.
      if (item.engine === "strata")
        return { ...item, install: "staged" as const };
      // vLLM: a press refused for card memory, before any server existed.
      if (item.engine === "vllm")
        return {
          ...item,
          cpu_fallback: false,
          install: "staged" as const,
          failure: {
            code: "gpu_memory_shortage" as const,
            device: radeon,
            required: 20 * gib,
            required_is_estimate: true,
            available: 3 * gib,
            total: 24 * gib,
          },
        };
      return item;
    });
    await addCoreBridge(page, bridge, {
      reviewedCatalogue,
      scenarios: { ...scenarios, linux: { ...scenarios.linux, engines } },
    });
    await page.setViewportSize(sizes[0]);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const strata = engineRow(block, "Strata");
    const vllm = engineRow(block, "vLLM");
    const ready = "Готов к запуску";
    const failed = "Не запустился";
    await expect(strata.locator("[data-install]")).toHaveText(ready);
    await expect(strata.getByText(failed, { exact: true })).toHaveCount(0);

    await expect(vllm.locator("[data-process]")).toHaveText(failed);
    await expect(vllm.locator("[data-install]")).toHaveCount(0);
    await expect(vllm.getByRole("alert")).toContainText(
      "должно быть свободно около 20",
    );
    await expect(vllm.getByRole("alert")).toContainText("свободно 3");

    await strata
      .getByRole("button", { name: words.ru.runGpu, exact: true })
      .click();
    await expect(strata.locator("[data-process]")).toHaveText(failed);
    await expect(strata.locator("[data-install]")).toHaveCount(0);
    for (const target of [strata, vllm])
      await expect(
        target.getByRole("button", { name: "Попробовать новую версию" }),
      ).toHaveCount(0);
  },
);

test(
  "a first start that core refuses reads as failed until the next press (ADE-814)",
  { tag: "@chromium" },
  async ({ page }) => {
    const engines = linuxRows().map((item) => {
      if (item.engine === "strata" || item.engine === "vllm")
        return { ...item, cpu_fallback: false, install: "staged" as const };
      // A running server keeps the page polling.
      if (item.engine === "ollama")
        return { ...item, process: "running" as const };
      return item;
    });
    await addCoreBridge(page, bridge, {
      reviewedCatalogue,
      scenarios: { ...scenarios, linux: { ...scenarios.linux, engines } },
      refuseStart: true,
    });
    await page.setViewportSize(sizes[0]);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const strata = engineRow(block, "Strata");
    const vllm = engineRow(block, "vLLM");
    const ready = "Готов к запуску";
    const failed = "Не запустился";
    await expect(strata.locator("[data-install]")).toHaveText(ready);
    await strata
      .getByRole("button", { name: words.ru.runGpu, exact: true })
      .click();
    await expect(strata.locator("[data-process]")).toHaveText(failed);
    await expect(strata.locator("[data-install]")).toHaveCount(0);
    await expect(strata.getByRole("alert")).toHaveCount(1);
    // A poll brings the same row anew, and the word stays.
    const reads = () =>
      page.evaluate(
        () =>
          (window as unknown as { adeEngineReads: { count: number } })
            .adeEngineReads.count,
      );
    const before = await reads();
    await expect.poll(reads).toBeGreaterThan(before + 1);
    await expect(strata.locator("[data-process]")).toHaveText(failed);
    await expect(strata.locator("[data-install]")).toHaveCount(0);
    // The next press takes it back.
    await vllm
      .getByRole("button", { name: words.ru.runGpu, exact: true })
      .click();
    await expect(vllm.locator("[data-process]")).toHaveText(failed);
    await expect(strata.locator("[data-install]")).toHaveText(ready);
    await expect(strata.getByText(failed, { exact: true })).toHaveCount(0);
  },
);

test(
  "the block says what its engines are",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { block } = await block390(page, "linux");
    await expect(
      block.getByText(words.ru.intro, { exact: true }),
    ).toBeVisible();
  },
);

test(
  "a pending GPU row shows its status beside Install",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { block } = await block390(page, "linux");
    const strata = engineRow(block, "Strata");
    await expect(strata.getByRole("button")).toHaveText([words.ru.install]);
    await expect(
      strata.locator('[data-gpu="verification_pending"]'),
    ).toHaveText(words.ru.pending);
    await expect(
      strata.locator('[data-gpu="verification_pending"]'),
    ).toBeVisible();

    await expect(
      engineRow(block, "vLLM").getByText("Установить и запустить пока нельзя"),
    ).toHaveCount(0);
  },
);

test(
  "pending Strata and vLLM offer Install and Run without a CPU path (ADE-797)",
  { tag: "@chromium" },
  async ({ page }) => {
    const engines = linuxRows().map((item) =>
      item.engine === "vllm"
        ? {
            ...item,
            cpu_fallback: false,
            install: "installed" as const,
            version: "0.34.0",
          }
        : item,
    );
    await addCoreBridge(page, bridge, {
      reviewedCatalogue,
      scenarios: { ...scenarios, linux: { ...scenarios.linux, engines } },
    });
    await page.setViewportSize(sizes[0]);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    const strata = engineRow(block, "Strata");
    const vllm = engineRow(block, "vLLM");
    for (const target of [strata, vllm]) {
      await expect(
        target.locator('[data-gpu="verification_pending"]'),
      ).toHaveText(words.ru.pending);
      await expect(
        target.getByText("Установить и запустить пока нельзя"),
      ).toHaveCount(0);
    }
    await strata
      .getByRole("button", { name: words.ru.install, exact: true })
      .click();
    await vllm
      .getByRole("button", { name: words.ru.runGpu, exact: true })
      .click();
    await expect(vllm.getByRole("alert")).toHaveText(words.ru.readinessFailed);
    await expect(vllm.locator("[data-install]")).toHaveText(
      "Новая версия не запустилась",
    );
    await expect(vllm.locator("[data-version]")).toHaveText("Версия 0.34.0");
    await expect(vllm.getByRole("button")).toHaveText([words.ru.runGpu]);
    const sent = await page.evaluate(
      () =>
        (window as unknown as { adeEngineActions: unknown[] }).adeEngineActions,
    );
    expect(sent).toContainEqual({
      action: "engine",
      engine: "strata",
      backend: "hip",
      command: { kind: "install" },
    });
    expect(sent).toContainEqual({
      action: "engine",
      engine: "vllm",
      backend: "rocm",
      command: { kind: "start", model: "Apriel-Agent-26B-A4B-Preview" },
    });
  },
);

test(
  "Ollama shows once: its row is inside its own block",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { body } = await block390(page, "linux");
    const simple = await openSimple(body);
    await expect(
      simple.locator(".engines-simple .engines-row strong"),
    ).toHaveText(["llama-server Vulkan"]);
    const ollama = simple.getByRole("region", { name: words.ru.ollama });
    const facts = ollama.locator('.engines-hosted[data-engine="ollama"]');
    await expect(facts.getByText("Linux x86-64")).toBeVisible();
    await expect(facts.locator("[data-install]")).toHaveText(
      words.ru.installed,
    );
    await expect(body.locator('[data-engine="ollama"]')).toHaveCount(1);
    await expect(ollama.locator('[data-engine="ollama"]')).toHaveCount(1);
  },
);

test(
  "an installed Ollama that is stopped is offered Start, not Install",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { body } = await block390(page, "linux");
    const simple = await openSimple(body);
    const ollama = simple.getByRole("region", { name: words.ru.ollama });
    await expect(ollama.getByRole("button")).toHaveText([words.ru.startOllama]);
    await expect(ollama.getByRole("button")).toBeEnabled();
  },
);

test(
  "an installed Ollama whose start failed is offered Start, not Install",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { body } = await block390(page, "choice");
    const simple = await openSimple(body);
    const ollama = simple.getByRole("region", { name: words.ru.ollama });
    await expect(ollama.getByRole("button")).toHaveText([words.ru.startOllama]);
  },
);

test("the chosen model stays across a poll, and the run sends it", async ({
  page,
}) => {
  const { block } = await block390(page, "choice");
  const vllm = engineRow(block, "vLLM");
  const second = await vllm.locator("option").nth(1).getAttribute("value");
  expect(second).toBeTruthy();
  await vllm.getByRole("combobox").selectOption(second ?? "");
  const reads = () =>
    page.evaluate(
      () =>
        (window as unknown as { adeEngineReads: { count: number } })
          .adeEngineReads.count,
    );
  const before = await reads();
  await expect.poll(reads).toBeGreaterThan(before + 1);
  await expect(vllm.getByRole("combobox")).toHaveValue(second ?? "");
  await vllm.getByRole("button", { name: words.ru.runGpu }).click();
  const sent = await page.evaluate(
    () =>
      (window as unknown as { adeEngineActions: unknown[] }).adeEngineActions,
  );
  expect(sent).toContainEqual({
    action: "engine",
    engine: "vllm",
    backend: "rocm",
    command: { kind: "start", model: second },
  });
});

test(
  "the replacement model is starting while the prior process still reports running",
  { tag: "@chromium" },
  async ({ page }) => {
    const engines = linuxRows().map((item) =>
      item.engine === "vllm" || item.engine === "strata"
        ? {
            ...item,
            cpu_fallback: false,
            install: "installed" as const,
            version: "1.0.0",
            process: "running" as const,
            transition: "starting" as const,
            model: "model-b",
          }
        : item,
    );
    await addCoreBridge(page, bridge, {
      reviewedCatalogue,
      scenarios: { ...scenarios, linux: { ...scenarios.linux, engines } },
    });
    await page.setViewportSize(sizes[0]);
    const body = await visit(page, "linux");
    const block = body.getByRole("region", {
      name: words.ru.title,
      exact: true,
    });
    for (const name of ["Strata", "vLLM"]) {
      const target = engineRow(block, name);
      await expect(
        target.getByText("Модель model-b", { exact: true }),
      ).toBeVisible();
      await expect(target.getByText("Запуск…", { exact: true })).toBeVisible();
      await expect(
        target.getByText(words.ru.running, { exact: true }),
      ).toHaveCount(0);
      await expect(target.getByRole("button")).toHaveCount(0);
    }
  },
);

test(
  "a running Strata or vLLM row keeps the page polling, so its exit shows",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { block } = await block390(page, "verified");
    const vllm = engineRow(block, "vLLM");
    await expect(vllm.locator("[data-process]")).toHaveAttribute(
      "data-process",
      "running",
    );
    await page.evaluate(() =>
      dispatchEvent(new Event("ade-fixture-engine-exit")),
    );
    await expect(vllm.locator("[data-process]")).toHaveAttribute(
      "data-process",
      "failed",
    );
  },
);

test(
  "identical cards are counted in the placement and in the device list",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { block } = await block390(page, "verified");
    await expect(
      engineRow(block, "vLLM").locator('[data-placement="requested"]'),
    ).toHaveText(words.ru.requested);
    await expect(block.locator(".engines-devices li")).toHaveText([
      words.ru.cards,
    ]);
  },
);

test(
  "a placement in one model part shows only its device",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { block } = await block390(page, "verified");
    await expect(
      engineRow(block, "vLLM").locator('[data-placement="effective"]'),
    ).toHaveText(words.ru.effective);
  },
);

test(
  "a row without a build shows only its refusal, with no labels",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { block } = await block390(page, "windows");
    const vllm = engineRow(block, "vLLM");
    await expect(vllm.locator("strong")).toHaveText("vLLM");
    await expect(vllm.getByText(words.ru.noBuild)).toHaveCount(0);
    await expect(vllm.locator(".engines-facts")).toHaveCount(0);
    await expect(vllm.locator("[data-install]")).toHaveCount(0);
    await expect(vllm.locator("[data-refusal]")).toHaveText(
      words.ru.unsupported,
    );
  },
);

test(
  "a row that runs on the CPU only has one label",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { body } = await block390(page, "windows");
    const simple = await openSimple(body);
    await expect(
      engineRow(simple, "llama-server CPU").locator(".engines-facts li"),
    ).toHaveText([words.ru.cpuOnly]);
    await expect(
      simple.locator('.engines-hosted[data-engine="ollama"] .engines-facts li'),
    ).toHaveText([words.ru.cpuOnly]);
  },
);

test("the CPU label is neutral and only a GPU verified is green", async ({
  page,
}) => {
  const { block } = await block390(page, "verified");
  const labels = engineRow(block, "vLLM").locator(".engines-facts");
  const color = (label: Locator) =>
    label.evaluate((element) => getComputedStyle(element).color);
  const neutral = await color(labels);
  expect(await color(labels.locator('[data-gpu="verified"]'))).not.toBe(
    neutral,
  );
  await expect(labels.locator('[data-cpu-fallback="yes"]')).toHaveCSS(
    "color",
    neutral,
  );
  const waiting = engineRow(
    (await visit(page, "linux")).getByRole("region", {
      name: words.ru.title,
      exact: true,
    }),
    "vLLM",
  ).locator(".engines-facts");
  await expect(waiting.locator('[data-gpu="verification_pending"]')).toHaveCSS(
    "color",
    await color(waiting),
  );
});

test(
  "an older core without engine rows shows the page as before",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize(sizes[0]);
    await prepare(page);
    const body = await visit(page, "older");
    await expect(body.locator(".local-models-engines > summary")).toHaveText(
      words.ru.simple,
    );
    await expect(body.locator(".engines")).toHaveCount(0);
    await body.locator(".local-models-engines > summary").click();
    await expect(body.getByText("Ollama не запущена")).toBeVisible();
    await expect(body.locator(".engines-simple")).toHaveCount(0);
    await expect(body.getByText(words.ru.pending, { exact: true })).toHaveCount(
      0,
    );
  },
);

/** ADE-808: frames for the PM, on a probe branch only. */
for (const english of [false, true])
  for (const width of [390, 800])
    test(
      `frames of vLLM installed without and with a model, ${english ? "en" : "ru"} ${width}`,
      { tag: "@chromium" },
      async ({ page }) => {
        const language = english ? "en" : "ru";
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 600,
        });
        await prepare(page, english);
        for (const [scenario, name] of [
          ["vllmNoModel", "installed-no-model"],
          ["vllmOneModel", "installed-one-model"],
        ] as const) {
          await visit(page, scenario, english);
          const row = page.locator('.engines-row[data-engine="vllm"]');
          await expect(row.locator("[data-version]")).toBeVisible();
          await row.evaluate((element) =>
            element.scrollIntoView({ block: "center" }),
          );
          const path = (kind: string) =>
            test
              .info()
              .outputPath(`ade808-${language}-${width}-${name}-${kind}.png`);
          await shot(page, { path: path("page"), animations: "disabled" });
          await shot(row, { path: path("row"), animations: "disabled" });
        }
      },
    );
