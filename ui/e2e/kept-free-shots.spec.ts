// ADE-26: screenshots of «Локальные модели» in «Настройки» with the two values
// of local-engines.md 11.4, and of the kept-free line beside the cards on the
// Local models page, in Russian and English at 390, 800 x 600, 1024, 1200 and
// 1440 px; the section also when the saved settings cannot be read, and the
// line as a paired phone sees it, at 390. The fake core is the one of
// engines.spec.ts with `settings.get` and `settings.set` of the two values.
// This file only takes the screenshots and is never merged.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type View = Result<"local_models.get">;
type Row = NonNullable<View["engines"]>[number];

const gib = 1024 ** 3;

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
      gpu: "verification_pending",
    }),
    row({
      engine: "llama_server",
      backend: "vulkan",
      cpu_fallback: true,
      gpu: "verification_pending",
      install: "installed",
      version: "b13361",
    }),
  ],
  devices: [
    {
      id: "pci:0000:03:00.0",
      backends: ["rocm", "hip", "vulkan"],
      name: "AMD Radeon RX 7900 XTX",
      total_bytes: 24 * gib,
      available_bytes: 22 * gib,
      unified: false,
    },
  ],
  gpu_kept_free: { with_screen_bytes: 6 * gib, without_screen_bytes: 2 * gib },
};

const saved: Record<string, number> = {
  gpu_kept_free_with_screen_gib: 6,
  gpu_kept_free_without_screen_gib: 2,
};

function bridge(
  setup: FixtureBuild & {
    snapshot: typeof snapshot;
    saved: typeof saved;
    phone: boolean;
    unreadable: boolean;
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
  const local = {
    runtime: "ollama",
    state: "unavailable",
    version: null,
    models: [],
    ram_available_bytes: 32 * 1024 ** 3,
    vram_available_bytes: null,
    catalogue: [],
    reviewed_catalogue: [],
    job: null,
    problem: null,
    ...setup.snapshot,
  };
  const values = { ...setup.saved };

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

  type Setting = { id: string; value?: number };
  const handlers: Record<string, (args: Setting) => object | undefined> = {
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
    "local_models.get": () => local,
    // The page opens with a refresh; this snapshot does not change.
    "local_models.action": () => local,
    "settings.get": ({ id }) =>
      id in values ? { value: values[id], configured: true } : undefined,
    "settings.set": ({ id, value }) => {
      if (!(id in values) || typeof value !== "number") return undefined;
      values[id] = value;
      return { value, configured: true };
    },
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
            ) as { t: string; id: number; op: string; args: Setting };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: [],
                limits,
                principal: setup.phone
                  ? {
                      kind: "phone",
                      via: "phone-session",
                      device_id: "01a254bc-f780-7005-8005-5eed0000000c",
                    }
                  : { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            } else if (
              frame.t === "req" &&
              setup.unreadable &&
              frame.op.startsWith("settings.")
            ) {
              // The preferences file cannot be read (local-engines.md 11.4).
              send({
                t: "res",
                id: frame.id,
                ok: false,
                ev: 1,
                error: {
                  code: "unavailable",
                  message: "The saved settings cannot be read",
                  retryable: true,
                  admitted: false,
                  details: { dependency: "preferences" },
                },
              });
            } else if (frame.t === "req") {
              const result = handlers[frame.op]?.(frame.args);
              send(
                result
                  ? { t: "res", id: frame.id, ok: true, ev: 1, result }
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
    section: "Локальные модели",
    withScreen: "Свободная память видеокарты с экраном",
    withoutScreen: "Свободная память видеокарты без экрана",
    line: "При запуске остаётся свободно",
    change: "Изменить",
    onComputer: "Изменить можно на компьютере, в «Настройках».",
    unreadable: "Не удалось прочитать сохранённые настройки.",
  },
  en: {
    page: "Local models",
    section: "Local models",
    withScreen: "Free memory of a card with a screen",
    withoutScreen: "Free memory of a card without a screen",
    line: "Kept free at the start",
    change: "Change",
    onComputer: "You can change it on the computer, in Settings.",
    unreadable: "Could not read the saved settings.",
  },
} as const;

async function prepare(
  page: Page,
  language: "ru" | "en",
  phone = false,
  unreadable = false,
) {
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  await addCoreBridge(page, bridge, { snapshot, saved, phone, unreadable });
}

async function capture(page: Page, name: string, focus: Locator) {
  await page.evaluate(() => document.fonts.ready);
  await focus.scrollIntoViewIfNeeded();
  const width = page.viewportSize()?.width ?? 0;
  const path = (suffix = "") =>
    test
      .info()
      .outputPath(
        `${test.info().project.name}-${name}-${String(width)}${suffix}.png`,
      );
  await shot(page, { path: path(), animations: "disabled" });
  await shot(focus, { path: path("-block"), animations: "disabled" });
}

for (const language of ["ru", "en"] as const) {
  const word = words[language];
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 800, height: 600 },
    { width: 1024, height: 768 },
    { width: 1200, height: 900 },
    { width: 1440, height: 900 },
  ] as const) {
    test.describe(`kept free, ${language} at ${String(viewport.width)}px`, () => {
      test.use({ viewport });

      test("the section in Settings", async ({ page }) => {
        await prepare(page, language);
        await page.goto("/?section=settings&settings=local_models");
        const section = page.locator(".local-models-settings");
        await expect(section.getByLabel(word.withScreen)).toHaveValue("6");
        await expect(section.getByLabel(word.withoutScreen)).toHaveValue("2");
        await expect(
          page.getByRole("heading", { level: 3, name: word.section }),
        ).toBeVisible();
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(viewport.width);
        await capture(
          page,
          `${language}-settings-local-models`,
          page.locator("section.settings-section"),
        );
      });

      test("the section when the saved settings cannot be read", async ({
        page,
      }) => {
        await prepare(page, language, false, true);
        await page.goto("/?section=settings&settings=local_models");
        const section = page.locator(".local-models-settings");
        await expect(section).toContainText(word.unreadable);
        await expect(section.getByRole("spinbutton")).toHaveCount(0);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(viewport.width);
        await capture(
          page,
          `${language}-settings-local-models-unreadable`,
          page.locator("section.settings-section"),
        );
      });

      test("the line beside the cards", async ({ page }) => {
        await prepare(page, language);
        await page.goto("/?section=local-models");
        const line = page.locator(".engines-kept-free");
        await expect(line).toContainText(word.line);
        await expect(
          line.getByRole("link", { name: word.change }),
        ).toBeVisible();
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(viewport.width);
        await line.scrollIntoViewIfNeeded();
        await capture(
          page,
          `${language}-local-models-kept-free`,
          page.locator("section.card.engines"),
        );
      });
    });
  }

  test.describe(`kept free on a paired phone, ${language} at 390px`, () => {
    test.use({ viewport: { width: 390, height: 844 } });

    test("the line says where to change it", async ({ page }) => {
      await prepare(page, language, true);
      await page.goto("/?section=local-models");
      const line = page.locator(".engines-kept-free");
      await expect(line).toContainText(word.line);
      await expect(line).toContainText(word.onComputer);
      await expect(line.getByRole("link")).toHaveCount(0);
      await capture(
        page,
        `${language}-local-models-kept-free-phone`,
        page.locator("section.card.engines"),
      );
    });
  });
}
