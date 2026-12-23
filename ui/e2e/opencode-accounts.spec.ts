import { expect, test, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

function coreBridge(setup: FixtureBuild) {
  const at = "2026-12-16T00:00:00.000Z";
  const epoch = "01a254bc-f780-7000-8000-1c0000000000";
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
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
    store: {
      state: "ok",
      schema_version: 18,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const clients = [
    "claude_code",
    "codex",
    "qwen_code",
    "antigravity",
    "open_code2",
  ].map((client) => ({
    client,
    installed: false,
    program: null,
    version: null,
    home_variable: null,
    default_home: null,
    multi_account: client !== "antigravity",
    checked_at: at,
    ...(client === "open_code2" && {
      launch_available: false,
      home_variables: [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
      ],
    }),
  }));
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let callbackId = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const ev = 1;
  const results: Record<string, object> = {
    "core.status": { ...status, limits },
    "events.subscribe": {
      sub: 1,
      cursor: { epoch, ev },
      snapshot: {
        core: status,
        projects: [],
        terminals: [],
        operations: [],
        worktrees: [],
        accounts: [],
      },
    },
    "account.list": { accounts: [] },
    "account.detect": { clients, candidates: [] },
  };
  Object.assign(window, {
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        callbacks.set(++callbackId, callback);
        return callbackId;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as { t: string; id: number; op: string };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t === "req") {
              const result = results[frame.op];
              send(
                result
                  ? { t: "res", id: frame.id, ev, ok: true, result }
                  : {
                      t: "res",
                      id: frame.id,
                      ev,
                      ok: false,
                      error: {
                        code: "unsupported",
                        message: "unsupported",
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

async function showDesktopRail(page: Page, width: number) {
  // Exercise the desktop layout at the width where ADE normally uses a drawer.
  if (width === 1024) {
    await page.addStyleTag({
      content: `
        .workspace { grid-template-columns: var(--sections-width) minmax(0, 1fr); }
        .sections { grid-row: 2; grid-column: 1; display: flex; }
        .shell { grid-row: 2; grid-column: 2; }
        .topbar-menu { display: none; }
      `,
    });
  }
  if (width > 390) await expect(page.locator(".sections")).toBeVisible();
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`OpenCode 2 is listed with account setup held at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: 900 });
    await addCoreBridge(page, coreBridge, {});
    await page.goto("/?section=settings&settings=accounts");
    await showDesktopRail(page, width);
    const card = page.locator(
      'section.accounts-client[data-client="open_code2"]',
    );
    await expect(
      card.getByRole("heading", { name: "OpenCode 2", exact: true }),
    ).toBeVisible();
    await expect(card.locator("p")).toHaveCount(3);
    await expect(card.getByRole("button")).toHaveCount(0);
    await expect(card.getByRole("combobox")).toHaveCount(0);
    await card.scrollIntoViewIfNeeded();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await shot(page, {
      path: info.outputPath(`opencode-accounts-${width}.png`),
    });
  });

  test(`the OpenCode 2 option is unavailable on the Agents page at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/?project=demo-lotos&tab=agents");
    await showDesktopRail(page, width);
    await expect(
      page.getByRole("tab", { name: "Агенты", exact: true }),
    ).toBeVisible();
    if (width > 390) {
      await expect(page.locator(".rail .project-list")).toBeVisible();
    }
    await shot(page, { path: info.outputPath(`opencode-agents-${width}.png`) });
    await page
      .getByRole("button", { name: "Добавить роль", exact: true })
      .click();
    const form = page.getByRole("form", { name: "Добавить роль", exact: true });
    await expect(form).toBeVisible();
    const client = form.getByRole("combobox", { name: "Клиент", exact: true });
    await client.click();
    const choices = form.getByRole("listbox", { name: "Клиент", exact: true });
    await expect(
      choices.getByRole("option", { name: "Claude", exact: true }),
    ).toBeVisible();
    await expect(
      choices.getByRole("option", { name: "OpenCode 2", exact: true }),
    ).toHaveCount(0);
    await client.press("Escape");
    await expect(choices).toBeHidden();
    await shot(page, {
      path: info.outputPath(`opencode-role-form-${width}.png`),
    });
  });
}

const sentences = {
  ru: "Создание картинок и видео, автоматизации OpenCode и публикация файлов в OpenCode Console в adehq выключены.",
  en: "Image and video generation, OpenCode automations and publishing files to OpenCode Console are off in adehq.",
};

for (const language of ["ru", "en"] as const) {
  for (const width of [390, 1440]) {
    test(`frame of the OpenCode card, ${language}, ${width}px`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: 900 });
      await page.addInitScript((chosen) => {
        localStorage.setItem("ade.ui.language.v1", chosen);
      }, language);
      await addCoreBridge(page, coreBridge, {});
      await page.goto("/?section=settings&settings=accounts");
      await expect(page.locator("html")).toHaveAttribute("lang", language);
      const card = page.locator(
        'section.accounts-client[data-client="open_code2"]',
      );
      await expect(card.getByText(sentences[language])).toBeVisible();
      await card.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`card-${language}-${width}-page.png`),
      });
      await shot(card, {
        path: info.outputPath(`card-${language}-${width}.png`),
      });
    });
  }
}
