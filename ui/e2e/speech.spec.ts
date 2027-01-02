import { expect, test, type Page } from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

const project = "01a254bc-f780-7001-8001-83000000001a";
const terminal = "01a254bc-f780-7002-8002-83000000002a";
const role = "01a254bc-f780-7003-8003-83000000003a";

type Scene = FixtureBuild & {
  locale: "en" | "ru";
  project: string;
  terminal: string;
  role: string;
};

function bridge(setup: Scene) {
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const at = "2026-12-31T10:00:00.000Z";
  const epoch = "01a254bc-f780-7000-8000-83000000000a";
  const core = {
    version: "0.1.0",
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
    limits,
    store: { state: "ok", schema_version: 4, path: "/state/ade.sqlite3" },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const project = {
    id: setup.project,
    key: "speech",
    name: "Speech fixture",
    path: "/projects/speech",
    canonical_path: "/projects/speech",
    common_dir: "/projects/speech/.git",
    default_branch: "main",
    state: "ok",
    added_at: at,
    summary: {
      worktrees: {
        total: 0,
        sibling: 0,
        external: 0,
        missing: 0,
        possible_survivors: 0,
      },
      terminals: { running: 0 },
    },
  };
  const session = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";
  const tab = {
    id: setup.terminal,
    project_id: setup.project,
    worktree_id: null,
    cwd: project.path,
    shell: { program: "/usr/bin/codex", args: [] },
    title: "Codex",
    title_user: "Codex",
    title_program: null,
    size: { cols: 80, rows: 24 },
    state: "exited",
    generation: 1,
    process: null,
    exit: {
      reason: "closed",
      status: { kind: "unix_code", code: 0 },
      forced: false,
      at,
    },
    survivors: "none",
    output_epoch: epoch,
    seq_head: 0,
    attached: 0,
    position: 0,
    created_at: at,
    agent: {
      role_id: setup.role,
      client: "codex",
      session_mode: "new",
      model: "fixture",
      effort: "high",
      state: "ended",
      state_since: at,
      session: {
        client: "codex",
        id: session,
        bound_by: "launch",
        verification: "verified",
        resumable: false,
      },
      notes: [],
      last_error: null,
    },
  };
  const replies = [0, 1, 3].map((offset) => ({
    terminal_id: setup.terminal,
    session_id: session,
    generation: 1,
    offset,
    n: 0,
    reply_id: String(offset).repeat(64),
  }));
  const items = [
    setup.locale === "en" ? "The build passed." : "Сборка завершена.",
    setup.locale === "en"
      ? "The next answer passed too."
      : "Следующая проверка тоже завершена.",
    setup.locale === "en"
      ? "Still working on this answer."
      : "Работа над ответом продолжается.",
    setup.locale === "en" ? "A third answer is ready." : "Третий ответ готов.",
  ].map((text, offset) => ({
    kind: "message",
    role: "assistant",
    text,
    offset,
    n: 0,
    at,
    truncated: false,
  }));
  let installed = localStorage.getItem("speech-fixture-installed") === "true";
  let thread = 1;
  let index = 0;
  let channel: ((message: unknown) => void) | undefined;
  let pending:
    { id: string; stream: number; fail: boolean; attempts: number } | undefined;
  const callbacks = new Map<number, (message: unknown) => void>();
  const media: {
    started: number;
    stopped: number;
    rate: number;
    requests: number;
    deliver: () => void;
    complete: () => void;
  } = {
    started: 0,
    stopped: 0,
    rate: 1,
    requests: 0,
    deliver() {},
    complete() {},
  };
  let ended: (() => void) | null = null;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  // Keep rendering deterministic while exercising the production player, frame
  // decoder and binary transport bridge. Hosted Rust covers the native WAVs.
  class AudioFixture {
    resume() {
      return Promise.resolve();
    }
    close() {
      return Promise.resolve();
    }
    decodeAudioData() {
      return Promise.resolve({});
    }
    destination = {};
    createBufferSource() {
      return {
        buffer: null,
        set onended(listener: () => void) {
          ended = listener;
        },
        connect() {},
        disconnect() {},
        playbackRate: {
          set value(rate: number) {
            media.rate = rate;
          },
        },
        start() {
          media.started++;
        },
        stop() {
          media.stopped++;
        },
      };
    }
  }
  function send(value: object) {
    const payload = encoder.encode(JSON.stringify(value));
    const message = new Uint8Array(1 + payload.length);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  function receive(frame: {
    t: string;
    id: number;
    op: string;
    args: { after?: number; reply?: { offset: number }; job_id?: string };
  }) {
    const { id, op, args } = frame;
    const reply = (result: object) =>
      send({ t: "res", id, ev: 0, ok: true, result });
    const refusal = (reason: string) =>
      send({
        t: "res",
        id,
        ev: 0,
        ok: false,
        error: {
          code: "conflict",
          message: "Speech unavailable",
          retryable: false,
          admitted: false,
          details: { reason, download_bytes: 139578208 },
        },
      });
    const rows = () =>
      ["ru", "en"].map((language) => ({
        language,
        voice: "supertonic-3-m1",
        download_bytes: 139578208,
        downloaded_bytes: installed ? 139578208 : 0,
        status: installed ? "installed" : "missing",
        licence: "BigScience Open RAIL-M",
        licence_url: "https://example.invalid/licence",
        licence_revision: "aafc6e32416a594460b32413efc49d7fe4ce6d46",
      }));
    if (frame.t === "hello") {
      send({
        t: "welcome",
        protocol: 1,
        core,
        limits,
        features: ["agents", "speech"],
        principal: { kind: "owner", via: "peer" },
        grants: [{ ops: ["*"], scope: { kind: "all" } }],
      });
      return;
    }
    if (frame.t !== "req") return;
    switch (op) {
      case "core.status":
        reply(status);
        break;
      case "events.subscribe":
        reply({
          sub: 1,
          cursor: { epoch, ev: 0 },
          snapshot: {
            core: status,
            projects: [project],
            terminals: [tab],
            operations: [],
            worktrees: [],
            accounts: [],
          },
        });
        break;
      case "terminal.list":
        reply({ terminals: [tab] });
        break;
      case "project.list":
        reply({ projects: [project] });
        break;
      case "worktree.list":
        reply({ worktrees: [] });
        break;
      case "speech.state":
        reply({ rows: rows() });
        break;
      case "speech.download":
        installed = true;
        localStorage.setItem("speech-fixture-installed", "true");
        reply({ rows: rows() });
        break;
      case "speech.delete":
        installed = false;
        localStorage.removeItem("speech-fixture-installed");
        reply({ rows: rows() });
        break;
      case "dialogue.read":
        reply({
          state: "available",
          client: "codex",
          session_id: session,
          generation: 1,
          items: args.after ? [] : items,
          speech_replies: replies,
          start: args.after ?? 0,
          end: 4,
          size: 4,
          older: false,
          more: false,
        });
        break;
      case "speech.speak": {
        if (args.reply && !installed) {
          refusal("voice_not_installed");
          break;
        }
        thread++;
        pending = {
          stream: thread,
          id: `01a254bc-f780-7000-8000-${String(thread).padStart(12, "0")}`,
          fail: args.reply?.offset === 1,
          attempts: 0,
        };
        reply({ job_id: pending.id, stream_id: pending.stream });
        break;
      }
      case "speech.next": {
        reply({});
        if (!pending || pending.id !== args.job_id) break;
        const job = pending;
        media.complete = () => {
          send({
            t: "evt",
            stream: job.stream,
            name: "speech.job",
            data: { job_id: job.id, state: "done" },
          });
          ended?.();
        };
        media.requests++;
        job.attempts++;
        if (job.attempts !== 1) break;
        send({
          t: "evt",
          stream: job.stream,
          name: "speech.job",
          data: { job_id: job.id, state: "preparing" },
        });
        media.deliver = () => {
          if (pending !== job) return;
          if (job.fail) {
            send({
              t: "evt",
              stream: job.stream,
              name: "speech.job",
              data: {
                job_id: job.id,
                state: "failed",
                reason: "helper_failed",
              },
            });
            return;
          }
          send({
            t: "evt",
            stream: job.stream,
            name: "speech.job",
            data: { job_id: job.id, state: "streaming", bytes: 44 },
          });
          const message = new Uint8Array(61);
          message[0] = 1;
          message[1] = 1;
          new DataView(message.buffer, 1).setUint32(4, job.stream);
          channel?.({ index: index++, message });
        };
        break;
      }
      case "speech.stop":
        if (pending?.id === args.job_id) pending = undefined;
        reply({});
        break;
      default:
        send({
          t: "res",
          id,
          ev: 0,
          ok: false,
          error: {
            code: "unsupported",
            message: op,
            retryable: false,
            admitted: false,
            details: {},
          },
        });
    }
  }
  Object.assign(window, {
    AudioContext: AudioFixture,
    speechFixture: media,
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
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
          case "core_send":
            receive(
              JSON.parse(decoder.decode((args as Uint8Array).subarray(1))),
            );
            return null;
          default:
            return null;
        }
      },
    },
  });
}

const media = (
  page: Page,
  field: "started" | "stopped" | "rate" | "requests",
) =>
  page.evaluate(
    (key) => Reflect.get(Reflect.get(window, "speechFixture"), key),
    field,
  );
const deliver = (page: Page) =>
  page.evaluate(() => Reflect.get(window, "speechFixture").deliver());

for (const locale of ["en", "ru"] as const) {
  for (const width of [390, 800, 1024, 1200, 1440]) {
    test(`speech settings and reply playback at ${width}px in ${locale} @nightly-webkit`, async ({
      page,
    }, info) => {
      const word = (en: string, ru: string) => (locale === "en" ? en : ru);
      const capture = (state: string) =>
        shot(page, {
          path: info.outputPath(`${locale}-${width}-${state}.png`),
          animations: "disabled",
        });
      await page.setViewportSize({ width, height: width === 800 ? 600 : 860 });
      await addCoreBridge(page, bridge, { locale, project, terminal, role });
      await page.goto("/?section=settings&settings=speech");
      await expect(
        page.getByRole("heading", {
          name: word("Speech", "Озвучка"),
          exact: true,
        }),
      ).toBeVisible();
      const download = page.getByRole("button", {
        name: word("Download", "Скачать"),
        exact: true,
      });
      await expect(download).toHaveCount(2);
      await expect(download.first()).toBeDisabled();
      await expectColumns(page);
      await capture("settings-missing");
      const listen = word("Listen", "Слушать");
      const stop = word("Stop", "Стоп");
      await page
        .getByRole("button", { name: listen, exact: true })
        .first()
        .click();
      await expect.poll(() => media(page, "requests")).toBe(1);
      await deliver(page);
      await expect.poll(() => media(page, "started")).toBe(1);
      await capture("settings-preview");
      await page.getByRole("button", { name: stop, exact: true }).click();
      await page
        .getByRole("checkbox", {
          name: new RegExp(
            word("I accept the voice licence", "Принимаю лицензию голоса"),
          ),
        })
        .check();
      await download.first().click();
      await expect(
        page.getByText(word("Installed", "Установлено"), { exact: false }),
      ).toHaveCount(2);
      await capture("settings-installed");

      const goDialogue = async () => {
        await page.goto(
          `/?project=${project}&tab=terminals&terminal=${terminal}`,
        );
        const reveal = page.getByRole("button", {
          name: word("Dialogue", "Диалог"),
          exact: true,
        });
        if (width < 1120) await reveal.click();
      };
      await goDialogue();
      const dialogue = page.locator(".dialogue-list");
      const buttons = dialogue.getByRole("button", {
        name: listen,
        exact: true,
      });
      const first = dialogue.locator("li").nth(0);
      const second = dialogue.locator("li").nth(1);
      const third = dialogue.locator("li").nth(3);
      await expect(buttons).toHaveCount(3);
      await capture("dialogue-ready");
      await first.getByRole("button", { name: listen }).click();
      await expect(first.getByRole("status")).toContainText(
        word("Preparing audio", "Готовим звук"),
      );
      await expect.poll(() => media(page, "requests")).toBe(1);
      await capture("preparing");
      await deliver(page);
      await expect.poll(() => media(page, "started")).toBe(1);
      await first.getByLabel(word("Speed", "Скорость")).selectOption("1.5");
      await expect.poll(() => media(page, "rate")).toBe(1.5);
      await capture("playing");
      await third.getByRole("button", { name: listen }).click();
      await expect.poll(() => media(page, "stopped")).toBe(1);
      await expect(first.getByRole("button", { name: listen })).toBeVisible();
      await expect(third.getByRole("status")).toContainText(
        word("Preparing audio", "Готовим звук"),
      );
      await expect.poll(() => media(page, "requests")).toBe(3);
      await deliver(page);
      await expect.poll(() => media(page, "started")).toBe(2);
      await page.evaluate(() =>
        Reflect.get(window, "speechFixture").complete(),
      );
      await expect(third.locator(".speech-reply-controls")).toHaveCount(0);
      await expect(third.getByRole("button", { name: stop })).toHaveCount(0);
      await expect(third.getByRole("button", { name: listen })).toBeVisible();
      await capture("done");
      await first.getByRole("button", { name: listen }).click();
      await first.getByRole("button", { name: stop }).click();
      await expect(first.locator(".speech-reply-controls")).toHaveCount(0);
      await expect(first.getByRole("button", { name: stop })).toHaveCount(0);
      await expect(first.getByRole("button", { name: listen })).toBeVisible();
      await capture("stopped");
      const beforeFailure = await media(page, "requests");
      await second.getByRole("button", { name: listen }).click();
      await expect(second.getByRole("status")).toContainText(
        word("Preparing audio", "Готовим звук"),
      );
      await expect
        .poll(() => media(page, "requests"))
        .toBeGreaterThan(beforeFailure);
      await deliver(page);
      await expect(second.getByRole("status")).toContainText(
        word("Could not play audio", "Не удалось воспроизвести звук"),
      );
      await capture("failed");
      await page.evaluate(() =>
        localStorage.removeItem("speech-fixture-installed"),
      );
      await goDialogue();
      await dialogue.getByRole("button", { name: listen }).first().click();
      await expect(
        dialogue.getByRole("link", {
          name: word("Download the voice", "Скачать голос"),
        }),
      ).toBeVisible();
      await capture("dialogue-missing");
    });
  }
}
