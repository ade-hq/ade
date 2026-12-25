// ADE-24: screenshots of the Engines block with both memory refusals of a card
// launch on its rows (local-engines.md 11.3, 11.6 and 11.7), in Russian and
// English at 390, 1024, 1200 and 1440 px, with the rail open. The fake core
// answers with one Linux snapshot: vLLM ROCm refused for too little free memory
// on a card that `devices` names, and Strata HIP refused for a card without a
// reading that `devices` does not list. This file only takes the screenshots
// and is never merged.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import type { Args, Result } from "../src/ipc/wire";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type View = Result<"local_models.get">;
type Row = NonNullable<View["engines"]>[number];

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
const unread = "pci:0000:04:00.0";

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

const snapshot: Pick<View, "engines" | "devices" | "gpu_kept_free"> = {
  engines: [
    row({
      engine: "vllm",
      backend: "rocm",
      cpu_fallback: true,
      gpu: "verified",
      install: "installed",
      version: "0.14.1",
      failure: {
        code: "gpu_memory_shortage",
        device: radeon,
        required: 20 * gib,
        required_is_estimate: true,
        available: 13 * gib,
        total: 24 * gib,
      },
    }),
    row({
      engine: "strata",
      backend: "hip",
      gpu: "verified",
      install: "installed",
      version: "0.3.1",
      failure: { code: "gpu_memory_unknown", device: unread },
    }),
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
  ],
  devices: [
    {
      id: radeon,
      backends: ["rocm", "hip", "vulkan"],
      name: "AMD Radeon RX 7900 XTX",
      total_bytes: 24 * gib,
      available_bytes: 13 * gib,
      unified: false,
    },
  ],
  gpu_kept_free: { with_screen_bytes: 2 * gib, without_screen_bytes: gib },
};

function bridge(
  setup: FixtureBuild & {
    reviewedCatalogue: typeof reviewedCatalogue;
    snapshot: typeof snapshot;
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
  const engines = setup.snapshot;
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
          total_bytes: 4_800_000_000,
          failure: null,
        };
        delete target.failure;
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
              const handler = handlers[frame.op];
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
    shortage:
      "Не удалось запустить: на видеокарте AMD Radeon RX 7900 XTX должно быть свободно около 20 ГБ вместе с запасом, а свободно 13 ГБ из 24 ГБ. Закройте программы, которые её занимают, или выберите модель поменьше.",
    unknown:
      "Не удалось узнать, сколько памяти свободно на видеокарте pci:0000:04:00.0, поэтому модель на ней не запускается.",
  },
  en: {
    page: "Local models",
    title: "Engines",
    shortage:
      "Could not start: AMD Radeon RX 7900 XTX needs about 20 GB free, the reserve included, and 13 GB of 24 GB is free. Close the programs that use it or choose a smaller model.",
    unknown:
      "Could not read the free memory of card pci:0000:04:00.0, so the model does not start on it.",
  },
} as const;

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

/**
 * The page with the block at the top of the view, the block alone, and below
 * 1200 px the open drawer of the rail.
 */
async function capture(page: Page, block: Locator) {
  await page.evaluate(() => document.fonts.ready);
  await block.evaluate((element) => element.scrollIntoView({ block: "start" }));
  const width = page.viewportSize()?.width ?? 0;
  const path = (suffix: string) =>
    test
      .info()
      .outputPath(
        `${test.info().project.name}-${width}-engines-memory-refusals${suffix}.png`,
      );
  await shot(block, { path: path("-block"), animations: "disabled" });
  if (width >= 1200) {
    await expect(page.locator(".sections")).toBeVisible();
    await shot(page, { path: path(""), animations: "disabled" });
  } else {
    await shot(page, { path: path(""), animations: "disabled" });
    await page.locator(".topbar-menu").click();
    await expect(page.locator("dialog.drawer[open]")).toBeVisible();
    await shot(page, { path: path("-rail"), animations: "disabled" });
    await page.keyboard.press("Escape");
  }
}

for (const viewport of sizes) {
  for (const english of [false, true]) {
    const word = english ? words.en : words.ru;
    const language = english ? "en" : "ru";
    test(
      `the memory refusals of the engine rows in ${language} at ${viewport.width}px`,
      {
        tag: "@chromium",
        annotation: [
          {
            type: "why-widths",
            description:
              "local-engines.md 11.7 asks for screenshots at 390, 1024, 1200 and 1440 px",
          },
          {
            type: "why-languages",
            description:
              "local-engines.md 11.7 asks for screenshots in Russian and English",
          },
        ],
      },
      async ({ page }) => {
        await page.setViewportSize(viewport);
        if (english)
          await page.addInitScript(() => {
            localStorage.setItem("ade.ui.language.v1", "en");
          });
        await addCoreBridge(page, bridge, { reviewedCatalogue, snapshot });
        await page.goto("/?section=local-models");
        const body = page.locator('[data-usage="local-models"]');
        await expect(
          body.getByRole("heading", { level: 2, name: word.page }),
        ).toBeVisible();
        const block = body.getByRole("region", {
          name: word.title,
          exact: true,
        });
        await expect(block).toBeVisible();
        await expect(
          engineRow(block, "vLLM ROCm").getByRole("alert"),
        ).toHaveText(word.shortage);
        await expect(
          engineRow(block, "Strata HIP").getByRole("alert"),
        ).toHaveText(word.unknown);
        await wordsIntact(block);
        await capture(page, block);
      },
    );
  }
}
