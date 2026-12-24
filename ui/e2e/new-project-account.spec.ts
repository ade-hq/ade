// ADE-664: the first project of a person who has no account yet. The plan
// names the missing account and solves it in place: the account is added and
// signed in to under the problem, the plan checks itself again, and «Да,
// создать» makes the project. The core is a stand-in in the page: no account,
// sign-in or folder of this machine is involved. The buttons of the other
// problems and the checks themselves are in `src/wizard/setup.test.ts`.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_AccountInstall,
  Common_account_create_args,
  Common_Project,
  Common_ProjectCreateDraftArgs,
  Common_ProjectCreatePlan,
  Common_ProjectCreation,
} from "../src/ipc/wire.generated";

/** What the computer has when the page opens. */
interface Scenario {
  installed: boolean;
  account: boolean;
}

type Setup = FixtureBuild & { scenario: Scenario };

interface Stand {
  calls: { op: string; args: Record<string, unknown> }[];
  /** The browser sign-in on the computer has ended well. */
  signedIn(): void;
  /** The vendor's installer has ended well. */
  installed(): void;
}

function coreBridge(setup: Setup) {
  const at = "2026-12-24T09:00:00.000Z";
  const epoch = "01a254bc-f780-7000-8000-664000000000";
  const root = "/home/owner/project";
  const id = (part: number) =>
    `01a254bc-f780-7${String(part).padStart(3, "0")}-8000-664000000000`;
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
    projects_root: root,
  };
  let installed = setup.scenario.installed;
  const accounts: Common_Account[] = [];
  const projects: Common_Project[] = [];
  const calls: Stand["calls"] = [];

  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const emit = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });

  function add(label: string): Common_Account {
    const path = "/state/accounts/claude_code/664";
    const account: Common_Account = {
      id: id(3),
      client: "claude_code",
      label,
      kind: "subscription",
      overage: "none",
      home: {
        path,
        canonical_path: path,
        location: "ade",
        origin: "created",
        state: "ok",
      },
      is_default: true,
      sign_in: {
        state: "signed_out",
        source: "vendor_status",
        method: null,
        checked_at: at,
        identity: null,
        plan: null,
        expires_at: null,
      },
      limits: null,
      projection: "none",
      created_at: at,
      updated_at: at,
    };
    accounts.push(account);
    return account;
  }
  if (setup.scenario.account) add("Рабочий");

  const install = (state: Common_AccountInstall["state"]) => ({
    install_id: id(6),
    client: "claude_code",
    state,
    script_sha256: null,
    exit_code: state === "succeeded" ? 0 : null,
    output: "Installing Claude Code",
    output_truncated: false,
    failure: null,
    failure_detail: null,
    program: null,
    version: null,
    started_at: at,
    finished_at: state === "succeeded" ? at : null,
  });
  const detected = () =>
    ["claude_code", "codex", "qwen_code", "antigravity"].map((client) => ({
      client,
      installed,
      program: installed ? `/home/owner/.local/bin/${client}` : null,
      version: null,
      home_variable: null,
      default_home: `/home/owner/.${client}`,
      multi_account: client !== "antigravity",
      checked_at: at,
      ...(!installed && {
        install: {
          platform: "linux",
          command: "bash <script>",
          script_url: "https://claude.ai/install.sh",
          source_host: "claude.ai",
          other_hosts: ["downloads.claude.ai"],
          files: ["~/.local/bin/claude"],
          profile_edit: "none",
          profile_files: [],
          notes: [],
        },
      }),
    }));

  function planFor(
    args: Common_ProjectCreateDraftArgs,
  ): Common_ProjectCreatePlan {
    const target = `${root}/${args.key}`;
    const account = accounts[0];
    const roles = args.roles.map((role) => ({
      key: role.key,
      title: role.title,
      client: role.client,
      account_id: role.start === "now" ? (account?.id ?? null) : null,
      start: role.start,
    }));
    // The core's own order: the account first, then the program.
    const refused = !account
      ? { code: "no_account", details: { client: "claude_code" } }
      : !installed
        ? { code: "client_not_installed", details: { client: "claude_code" } }
        : account.sign_in.state === "signed_out"
          ? {
              code: "account_unusable",
              details: { account_id: account.id, reason: "signed_out" },
            }
          : null;
    return {
      root: { display: root, canonical: root },
      target: { display: target, canonical: target },
      root_missing: false,
      kind: "new",
      found: "none",
      branch: "main",
      identity: { name: "ADE", email: "ade@example.invalid" },
      key: args.key,
      name: args.name,
      agent_mode: args.agent_mode,
      roles,
      writes: [
        { step: "folder", what: "dir", state: "pending", path: target },
        {
          step: "repository",
          what: "git_init",
          state: "pending",
          path: target,
        },
        { step: "register", what: "register", state: "pending", path: target },
        ...roles.map((role) => ({
          step: "roles" as const,
          what: "role" as const,
          state: "pending" as const,
          key: role.key,
        })),
      ],
      problems: refused
        ? roles.flatMap((role, place) =>
            role.start === "now" && role.client === "claude_code"
              ? [{ ...refused, pointer: `/roles/${place}/account_id` }]
              : [],
          )
        : [],
    };
  }

  function create(opId: string, args: Common_ProjectCreateDraftArgs) {
    const plan = planFor(args);
    const path = plan.target.display;
    const project: Common_Project = {
      id: id(2),
      key: plan.key,
      name: plan.name,
      path,
      canonical_path: path,
      common_dir: `${path}/.git`,
      default_branch: "main",
      state: "ok",
      summary: {
        worktrees: {
          total: 1,
          sibling: 0,
          external: 0,
          missing: 0,
          possible_survivors: 0,
        },
        terminals: { running: 0 },
      },
      added_at: at,
      agent_mode: plan.agent_mode,
    };
    const creation: Common_ProjectCreation = {
      id: opId,
      op_id: opId,
      name: plan.name,
      key: plan.key,
      kind: plan.kind,
      path,
      agent_mode: plan.agent_mode,
      plan_hash: "664",
      state: "done",
      steps: (["folder", "repository", "register", "roles"] as const).map(
        (step) => ({ step, state: "done" }),
      ),
      project_id: project.id,
      failure: null,
      left: [],
      created_at: at,
      updated_at: at,
    };
    projects.push(project);
    emit("project.added", { project });
    emit("project.creation.added", { creation });
    return { creation, project };
  }

  const stand: Stand = {
    calls,
    signedIn() {
      const account = accounts[0]!;
      account.sign_in = { ...account.sign_in, state: "signed_in" };
      emit("account.updated", { account });
    },
    installed() {
      installed = true;
      emit("account.install.updated", { install: install("succeeded") });
    },
  };

  function result(
    op: string,
    opId: string,
    args: Record<string, unknown>,
  ): object | null {
    switch (op) {
      case "core.status":
        return { ...status, limits };
      case "events.subscribe":
        return {
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects,
            terminals: [],
            operations: [],
            worktrees: [],
            accounts,
          },
        };
      case "project.list":
        return { root, projects, creations: [] };
      case "project.plan":
        return {
          plan: planFor(args.args as Common_ProjectCreateDraftArgs),
          plan_hash: "664",
        };
      case "project.create":
        return create(opId, args.args as Common_ProjectCreateDraftArgs);
      case "account.list":
        return { accounts };
      case "account.detect":
        return { clients: detected(), candidates: [] };
      case "account.create": {
        const account = add((args as Common_account_create_args).label);
        emit("account.added", { account });
        return { account, outcome: "created" };
      }
      case "account.sign_in":
        return { terminal_id: id(7) };
      case "account.install":
        return { install: install("running") };
      case "role.list":
        return { roles: [] };
      case "terminal.list":
        return { terminals: [] };
      case "worktree.list":
        return { worktrees: [] };
      default:
        return null;
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_STAND: stand,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const next = callbacks.size + 1;
        callbacks.set(next, callback);
        return next;
      },
      unregisterCallback(callback: number) {
        callbacks.delete(callback);
      },
      async invoke(command: string, body: unknown) {
        if (command === "core_open") {
          channel = callbacks.get(
            (body as { channel: { id: number } }).channel.id,
          );
          index = 0;
          return { conn: 1 };
        }
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          decoder.decode((body as Uint8Array).subarray(1)),
        ) as {
          t: string;
          id: number;
          op: string;
          op_id?: string;
          args: Record<string, unknown>;
        };
        if (frame.t === "hello")
          send({
            t: "welcome",
            protocol: 1,
            core,
            features: ["agents", "accounts", "create_project"],
            limits,
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        if (frame.t !== "req") return null;
        calls.push({ op: frame.op, args: frame.args });
        const answer = result(frame.op, frame.op_id ?? "", frame.args);
        send(
          answer
            ? { t: "res", id: frame.id, ev, ok: true, result: answer }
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
        return null;
      },
    },
  });
}

async function openPlan(page: Page, width: number, scenario: Scenario) {
  await page.setViewportSize({ width, height: width < 600 ? 844 : 900 });
  await addCoreBridge<Setup>(page, coreBridge, { scenario });
  await page.goto("/");
  await page.locator("[data-new-project]").click();
  const box = page.getByRole("region", { name: "Новый проект", exact: true });
  await box.getByLabel("Название", { exact: true }).fill("Магазин");
  for (const question of [
    "Где лежит код?",
    "Кто будет в команде?",
    "Что сделает adehq",
  ]) {
    await box.getByRole("button", { name: "Далее", exact: true }).click();
    await expect(box.getByRole("heading", { name: question })).toBeVisible();
  }
  return box;
}

const act = (page: Page, what: "signedIn" | "installed") =>
  page.evaluate(
    (what) => (window as unknown as { ADE_STAND: Stand }).ADE_STAND[what](),
    what,
  );

const asked = (page: Page, op: string) =>
  page.evaluate(
    (op) =>
      (window as unknown as { ADE_STAND: Stand }).ADE_STAND.calls
        .filter((call) => call.op === op)
        .map((call) => call.args),
    op,
  );

async function frame(page: Page, info: TestInfo, name: string) {
  // From the top, or the sticky bar is drawn over the middle of the frame.
  await page.evaluate(() => document.scrollingElement?.scrollTo(0, 0));
  const width = page.viewportSize()?.width ?? 0;
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
  await shot(page, {
    path: info.outputPath(`wizard-account-${name}-${width}.png`),
    animations: "disabled",
    fullPage: true,
  });
}

test("a first project without an account: added, signed in to and made without leaving the wizard", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "chromium", "one browser makes the first project");
  const box = await openPlan(page, 390, { installed: true, account: false });
  const yes = box.getByRole("button", { name: "Да, создать", exact: true });
  const why = box.getByText("Сначала решите то, что мешает.", { exact: true });
  const problems = box.locator(".wizard-problems");
  await expect(problems).toContainText("Для Claude Code нет аккаунта");
  await expect(
    problems.getByRole("button", { name: "Выбрать другого агента" }),
  ).toBeVisible();
  await expect(yes).toBeDisabled();
  await expect(why).toBeVisible();
  await frame(page, info, "problem");

  await problems.getByRole("button", { name: "Добавить аккаунт" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  await accounts.getByRole("button", { name: "Новый аккаунт" }).click();
  await accounts.getByRole("button", { name: "Создать", exact: true }).click();
  // The plan has asked again by itself: the sign-in is what is left.
  await expect(problems).toContainText("В аккаунте не выполнен вход");
  await expect(accounts.getByText("Остался вход в аккаунт.")).toBeVisible();
  await frame(page, info, "accounts");
  await accounts.getByRole("button", { name: "Войти", exact: true }).click();
  await expect.poll(() => asked(page, "account.sign_in")).toHaveLength(1);

  const plans = (await asked(page, "project.plan")).length;
  await act(page, "signedIn");
  await expect(box.getByText("Готово, план проверен заново.")).toBeVisible();
  // One change, one question: the answers are the same.
  expect(await asked(page, "project.plan")).toHaveLength(plans + 1);
  await expect(accounts).toHaveCount(0);
  await expect(problems).toHaveCount(0);
  await expect(why).toHaveCount(0);
  await frame(page, info, "done");
  await yes.click();
  await expect(page.locator("#project-title")).toHaveText("Магазин");
  expect(await asked(page, "project.create")).toMatchObject([
    { args: { name: "Магазин", key: "magazin" } },
  ]);
});

const crop = async (page: Page, info: TestInfo, name: string) => {
  await page.evaluate(() => document.fonts.ready);
  await frame(page, info, name);
};

for (const width of [390, 1024, 1200, 1440]) {
  test(`frames of no account at ${width}`, async ({
    page,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "frames");
    const box = await openPlan(page, width, {
      installed: true,
      account: false,
    });
    await crop(page, info, "1-problem");
    await shot(box.locator(".wizard-actions"), {
      path: info.outputPath(`wizard-account-1-switched-off-${width}.png`),
    });
    await box.getByRole("button", { name: "Добавить аккаунт" }).click();
    const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
    await expect(
      accounts.getByRole("button", { name: "Новый аккаунт" }),
    ).toBeVisible();
    await crop(page, info, "2-accounts-open");
    await accounts.getByRole("button", { name: "Новый аккаунт" }).click();
    await accounts
      .getByRole("button", { name: "Создать", exact: true })
      .click();
    await expect(accounts.getByText("Остался вход в аккаунт.")).toBeVisible();
    await crop(page, info, "3-sign-in-left");
    await act(page, "signedIn");
    await expect(box.getByText("Готово, план проверен заново.")).toBeVisible();
    await crop(page, info, "4-done");
    await shot(box.locator(".wizard-actions"), {
      path: info.outputPath(`wizard-account-4-switched-on-${width}.png`),
    });
  });
}

for (const width of [390, 1440]) {
  test(`frames of a sign-in and an install at ${width}`, async ({
    page,
    context,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "frames");
    const box = await openPlan(page, width, {
      installed: false,
      account: true,
    });
    await expect(box.locator(".wizard-problems")).toContainText(
      "Клиент агента не установлен",
    );
    await crop(page, info, "5-not-installed");
    await box
      .locator(".wizard-problems")
      .getByRole("button", { name: "Установить", exact: true })
      .click();
    const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
    await expect(accounts).toBeVisible();
    await expect(accounts.getByText("Ищем клиентов и их папки…")).toHaveCount(
      0,
    );
    await crop(page, info, "6-install-open");
    await act(page, "installed");
    // Installed: the plan asks again by itself, and the sign-in is next.
    await expect(box.locator(".wizard-problems")).toContainText(
      "В аккаунте не выполнен вход",
    );
    await expect(
      box
        .locator(".wizard-problems")
        .getByRole("button", { name: "Войти", exact: true }),
    ).toBeVisible();
    await crop(page, info, "7-signed-out");
    // Another agent for the role: its settings are open, focus on its client.
    await box.getByRole("button", { name: "Выбрать другого агента" }).click();
    await expect(
      box.getByRole("heading", { name: "Кто будет в команде?" }),
    ).toBeVisible();
    await expect(
      box.locator('[data-agent="pm"] [role="combobox"]').first(),
    ).toBeFocused();
    await crop(page, info, "8-other-agent");
    await page.close();

    // The window is closed: another one of the same device goes on.
    const next = await context.newPage();
    await next.setViewportSize({ width, height: width < 600 ? 844 : 900 });
    await addCoreBridge<Setup>(next, coreBridge, {
      scenario: { installed: true, account: false },
    });
    await next.goto("/");
    await next.locator("[data-new-project]").click();
    const again = next.getByRole("region", {
      name: "Новый проект",
      exact: true,
    });
    await expect(
      again.getByRole("heading", { name: "Кто будет в команде?" }),
    ).toBeVisible();
    await expect(again.getByText(/Продолжаем с того места/)).toBeVisible();
    await crop(next, info, "9-resumed");
    await again
      .locator('[data-agent="pm"]')
      .getByRole("button", { name: /Настро|Измен/ })
      .first()
      .click();
    await expect(
      again.getByText("Для Claude Code нет аккаунта").first(),
    ).toBeVisible();
    await crop(next, info, "10-agents-no-account");
    await again
      .getByRole("button", { name: "Добавить аккаунт" })
      .first()
      .click();
    await expect(
      again.getByRole("region", { name: "Аккаунты Claude Code" }),
    ).toBeVisible();
    await crop(next, info, "11-agents-accounts");
  });

  test(`frames of a clone link not kept at ${width}`, async ({
    page,
    context,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "frames");
    await page.setViewportSize({ width, height: width < 600 ? 844 : 900 });
    const scenario = { installed: true, account: true };
    await addCoreBridge<Setup>(page, coreBridge, { scenario });
    await page.goto("/");
    await page.locator("[data-new-project]").click();
    const box = page.getByRole("region", { name: "Новый проект", exact: true });
    await box.getByLabel("Название", { exact: true }).fill("Каталог");
    await box.getByRole("button", { name: "Далее", exact: true }).click();
    await box.getByRole("radio", { name: /Клонировать по ссылке/ }).check();
    const link = "https://git.example.org/team/sample.git";
    await box.getByLabel("Ссылка на репозиторий", { exact: true }).fill(link);
    await box.getByRole("button", { name: "Далее", exact: true }).click();
    await expect(
      box.getByRole("heading", { name: "Кто будет в команде?" }),
    ).toBeVisible();
    expect(
      await page.evaluate(() =>
        JSON.stringify([{ ...localStorage }, { ...sessionStorage }]),
      ),
    ).not.toContain("git.example.org");
    await page.close();
    const next = await context.newPage();
    await next.setViewportSize({ width, height: width < 600 ? 844 : 900 });
    await addCoreBridge<Setup>(next, coreBridge, { scenario });
    await next.goto("/");
    await next.locator("[data-new-project]").click();
    const again = next.getByRole("region", {
      name: "Новый проект",
      exact: true,
    });
    await expect(
      again.getByLabel("Ссылка на репозиторий", { exact: true }),
    ).toHaveValue("");
    await expect(again.getByText(/Введите ссылку ещё раз/)).toBeVisible();
    await crop(next, info, "12-link-not-kept");
    await again.getByRole("button", { name: "Отмена", exact: true }).click();
    expect(
      await next.evaluate(
        () =>
          localStorage.length === 0 ||
          !Object.keys(localStorage).some((key) => key.includes("newProject")),
      ),
    ).toBe(true);
  });
}
