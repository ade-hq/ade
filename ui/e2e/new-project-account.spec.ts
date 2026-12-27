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
  Common_account_register_args,
  Common_Project,
  Common_ProjectCreateDraftArgs,
  Common_ProjectCreatePlan,
  Common_ProjectCreation,
  Common_Terminal,
} from "../src/ipc/wire.generated";

/** What the computer has when the page opens. */
interface Scenario {
  installed: boolean;
  account: boolean;
  /** The client is set up in its usual folder, signed in there this way. */
  found?: "claude.ai" | "api_key";
  paidDefault?: string;
  trackDefaults?: boolean;
  pickedFolder?: string;
  /** Its first two checks fail, or its check waits for `answered`. */
  checks?: "fail first" | "wait";
  signInTab?: boolean;
}

type Setup = FixtureBuild & { scenario: Scenario };

interface Stand {
  calls: { op: string; args: Record<string, unknown> }[];
  /** The browser sign-in on the computer has ended well. */
  signedIn(): void;
  paidSignIn(): void;
  endSignIn(): void;
  /** The vendor's installer has ended well. */
  installed(): void;
  /** A second folder of the client turns up. */
  foundMore(): void;
  /** The client answers the check that waits. */
  answered(): void;
  /** No question about the plan gets an answer, and then each does again. */
  planCut(): void;
  planBack(): void;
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
  const found = setup.scenario.found ? ["/home/owner/.claude"] : [];
  let cut = false;
  let checks = 0;
  let waiting: (() => void) | undefined;
  const accounts: Common_Account[] = [];
  const projects: Common_Project[] = [];
  const calls: Stand["calls"] = [];
  let terminal: Common_Terminal | undefined;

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
  if (setup.scenario.paidDefault)
    add(setup.scenario.paidDefault).kind = "api_key";

  function addBesidePaidDefault(
    account: Common_Account,
    args: Common_account_create_args | Common_account_register_args,
  ) {
    if (!setup.scenario.paidDefault && !setup.scenario.trackDefaults) return;
    const previous = accounts.find(
      (item) => item !== account && item.is_default,
    );
    account.id = id(20 + accounts.length);
    account.kind = args.kind;
    account.is_default =
      (setup.scenario.trackDefaults === true && !previous) ||
      args.make_default === true;
    if (account.is_default && previous) {
      previous.is_default = false;
      emit("account.updated", { account: previous });
    }
  }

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
    const account =
      (setup.scenario.paidDefault
        ? accounts.find((item) => item.sign_in.state === "signed_in")
        : undefined) ?? accounts[0];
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
    paidSignIn() {
      const account = accounts[0]!;
      account.sign_in = {
        ...account.sign_in,
        state: "signed_in",
        method: "api_key",
      };
      emit("account.updated", { account });
    },
    endSignIn() {
      if (!terminal) throw new Error("No sign-in tab");
      const exit = {
        at: "2026-12-24T09:00:10.000Z",
        status: { kind: "unix_code", code: 1 } as const,
        reason: "exited" as const,
        forced: false,
      };
      terminal = { ...terminal, state: "exited", exit };
      emit("terminal.updated", { terminal });
      emit("terminal.exited", {
        terminal_id: terminal.id,
        generation: terminal.generation,
        exit,
        final_seq: 0,
      });
      const account = accounts[0]!;
      account.sign_in = {
        ...account.sign_in,
        checked_at: "2026-12-24T09:00:11.000Z",
      };
      emit("account.updated", { account });
    },
    installed() {
      installed = true;
      emit("account.install.updated", { install: install("succeeded") });
    },
    foundMore() {
      found.push("/home/owner/work/.claude");
    },
    answered() {
      waiting?.();
    },
    planCut() {
      cut = true;
    },
    planBack() {
      cut = false;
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
        if (cut) return null;
        return {
          plan: planFor(args.args as Common_ProjectCreateDraftArgs),
          plan_hash: "664",
        };
      case "project.create":
        return create(opId, args.args as Common_ProjectCreateDraftArgs);
      case "account.list":
        return { accounts };
      case "account.detect":
        return {
          clients: detected(),
          candidates: found.map((path, place) => ({
            client: "claude_code",
            path,
            found_by: place === 0 ? "client_default" : "scan",
            exists: true,
            account_id: null,
            generator: null,
          })),
        };
      case "account.create": {
        const account = add((args as Common_account_create_args).label);
        addBesidePaidDefault(account, args as Common_account_create_args);
        emit("account.added", { account });
        return { account, outcome: "created" };
      }
      case "account.probe_home": {
        checks += 1;
        const failing = setup.scenario.checks === "fail first";
        // Refused once, then out of time, which the core answers as unknown.
        if (failing && checks === 1) return null;
        const silent = failing && checks === 2;
        return {
          sign_in: {
            state: silent ? "unknown" : "signed_in",
            source: silent ? "none" : "vendor_status",
            method: silent ? null : (setup.scenario.found ?? null),
            checked_at: at,
            identity: null,
            plan: null,
            expires_at: null,
          },
        };
      }
      case "account.register": {
        // The check after it finds the sign-in that is in the folder.
        const { label, path, kind } = args as Common_account_register_args;
        const account = add(label ?? "");
        addBesidePaidDefault(account, args as Common_account_register_args);
        account.kind = kind;
        account.home = { ...account.home, path, canonical_path: path };
        account.sign_in = {
          ...account.sign_in,
          state: "signed_in",
          method: setup.scenario.found ?? null,
        };
        emit("account.added", { account });
        return { account, outcome: "registered" };
      }
      case "account.set_default": {
        const account = accounts.find((item) => item.id === args.account_id);
        if (!account) return null;
        const previous = accounts.find((item) => item.is_default);
        if (previous && previous !== account) {
          previous.is_default = false;
          emit("account.updated", { account: previous });
        }
        account.is_default = true;
        emit("account.updated", { account });
        return { account, previous_default_id: previous?.id ?? null };
      }
      case "account.sign_in":
        if (setup.scenario.signInTab) {
          terminal = {
            id: id(7),
            project_id: null,
            worktree_id: null,
            cwd: accounts[0]!.home.path,
            shell: { program: "/fixture/sign-in", args: [] },
            title: "Fixture sign-in",
            title_user: null,
            title_program: null,
            size: { cols: 40, rows: 12 },
            state: "running",
            generation: 1,
            process: null,
            exit: null,
            survivors: "none",
            output_epoch: epoch,
            seq_head: 0,
            attached: 0,
            position: 0,
            created_at: at,
          };
          emit("terminal.added", { terminal });
        }
        return { terminal_id: id(7) };
      case "account.install":
        return { install: install("running") };
      case "role.list":
        return { roles: [] };
      case "terminal.list":
        return { terminals: terminal ? [terminal] : [] };
      case "terminal.attach":
        if (!terminal) return null;
        return {
          stream: 1,
          mode: "control",
          mode_used: "snapshot",
          output_epoch: epoch,
          size: terminal.size,
          state: terminal.state,
          generation: terminal.generation,
          seq_head: terminal.seq_head,
          size_owner: false,
        };
      case "terminal.detach":
        return { stream: 1 };
      case "worktree.list":
        return { worktrees: [] };
      default:
        return null;
    }
  }

  Object.assign(window, {
    isTauri: true,
    ...(setup.scenario.pickedFolder
      ? { __ADE_DESKTOP__: { locale: "ru", ownFrame: false } }
      : {}),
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
        if (command === "plugin:dialog|open" && setup.scenario.pickedFolder)
          return setup.scenario.pickedFolder;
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
        const reply = () =>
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
        if (
          frame.op === "account.probe_home" &&
          setup.scenario.checks === "wait"
        )
          waiting = reply;
        else reply();
        if (frame.op === "terminal.attach" && answer && terminal) {
          const output = encoder.encode("Sign-in cancelled\r\n");
          send({
            t: "evt",
            stream: 1,
            name: "stream.snapshot",
            data: {
              snap: 1,
              seq: terminal.seq_head,
              generation: terminal.generation,
              ...terminal.size,
              encoding: "vt-replay-1",
              bytes: output.length,
            },
          });
          const message = new Uint8Array(17 + output.length);
          message[0] = 1;
          const header = new DataView(message.buffer, 1);
          header.setUint8(0, 2);
          header.setUint8(1, 1);
          header.setUint32(4, 1);
          message.set(output, 17);
          channel?.({ index: index++, message });
        }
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

const act = (page: Page, what: Exclude<keyof Stand, "calls">) =>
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

test(
  "an incomplete sign-in keeps its terminal in the wizard",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
      window.ADE_RENDERER = "dom";
    });
    const box = await openPlan(page, 390, {
      installed: true,
      account: true,
      signInTab: true,
    });
    await box
      .locator(".wizard-problems")
      .getByRole("button", { name: "Войти", exact: true })
      .click();
    const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
    await accounts.getByRole("button", { name: "Войти", exact: true }).click();
    const tab = accounts.getByRole("region", {
      name: "Терминал входа: Рабочий",
    });
    await expect(tab).toBeVisible();
    await act(page, "endSignIn");
    await expect(
      tab.getByText("Вход не завершён", { exact: true }),
    ).toBeVisible();
    await expect(
      tab.getByRole("button", { name: "Войти ещё раз" }),
    ).toBeEnabled();
    await expect(
      tab.getByRole("button", { name: "Закрыть", exact: true }),
    ).toBeEnabled();
    const screen = tab.locator(".terminal-screen");
    await screen.scrollIntoViewIfNeeded();
    await expect(
      screen.locator(".xterm-rows").getByText("Sign-in cancelled"),
    ).toBeVisible();
    await frame(page, info, "sign-in-incomplete");
  },
);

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
  // The problem's own button leads to the accounts and never closes them.
  await problems.getByRole("button", { name: "Войти", exact: true }).click();
  await expect(accounts).toBeFocused();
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

test("a client that is not installed is offered its install first, its sign-in after it", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one browser installs the client");
  const box = await openPlan(page, 390, { installed: false, account: true });
  const problems = box.locator(".wizard-problems");
  await expect(problems).toContainText("Программа агента не установлена");
  await problems.getByRole("button", { name: "Установить" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  await expect(
    accounts.getByRole("button", { name: "Установить", exact: true }),
  ).toBeVisible();
  const signIn = accounts.getByRole("button", { name: "Войти", exact: true });
  await expect(signIn).toHaveCount(0);

  await act(page, "installed");
  await expect(problems).toContainText("В аккаунте не выполнен вход");
  await expect(signIn).toBeVisible();
});

test("a client already set up in its usual folder is taken with one press", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "chromium", "one browser takes the folder");
  const box = await openPlan(page, 390, {
    installed: true,
    account: false,
    found: "claude.ai",
  });
  await box.getByRole("button", { name: "Добавить аккаунт" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  const take = accounts.getByRole("button", {
    name: "Добавить папку /home/owner/.claude",
  });
  await expect(take).toBeVisible();
  // The found folder first, then a new account, an API key and another folder.
  const shown = await accounts.getByRole("button").allTextContents();
  expect(shown.map((text) => text.trim())).toEqual([
    "Найдено: 1",
    "Проверить вход",
    "Добавить",
    "Новый аккаунт",
    "Добавить ключ API",
    "Добавить папку",
    "Закрыть",
  ]);
  await expect(
    accounts.getByRole("button", { name: "Добавить папку", exact: true }),
  ).toHaveAccessibleDescription(
    "Если настройки Claude Code уже находятся в другой папке.",
  );
  await frame(page, info, "found");

  // Another one is found when the person comes back: both stand in the list,
  // and neither is taken without a press.
  await act(page, "foundMore");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(
    accounts.getByRole("button", {
      name: "Добавить папку /home/owner/work/.claude",
    }),
  ).toBeVisible();
  await expect(take).toBeVisible();
  expect(await asked(page, "account.register")).toEqual([]);

  // Nobody was asked who is signed in there before the press.
  expect(await asked(page, "account.probe_home")).toEqual([]);
  await take.click();
  await expect(box.getByText("Готово, план проверен заново.")).toBeVisible();
  expect(await asked(page, "account.register")).toEqual([
    {
      client: "claude_code",
      path: "/home/owner/.claude",
      label: "Claude Code",
      kind: "subscription",
      overage: "unknown",
      projection: "none",
      make_default: true,
    },
  ]);
});

test("a found folder on an API key is taken only once the person has seen how it is paid", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "chromium", "one browser takes the folder");
  const box = await openPlan(page, 390, {
    installed: true,
    account: false,
    found: "api_key",
  });
  await box.getByRole("button", { name: "Добавить аккаунт" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  const take = accounts.getByRole("button", {
    name: "Добавить папку /home/owner/.claude",
  });
  const key = accounts.getByRole("radio", {
    name: "Ключ API, оплата по использованию",
  });
  await take.click();
  await expect(key).toBeChecked();
  await frame(page, info, "found-key");
  expect(await asked(page, "account.register")).toEqual([]);

  // Put aside and taken up again: the row has the client's answer already.
  await accounts.getByRole("button", { name: "Отмена", exact: true }).click();
  await expect(key).toHaveCount(0);
  await take.click();
  await expect(key).toBeChecked();
  expect(await asked(page, "account.probe_home")).toHaveLength(1);

  await accounts.getByRole("button", { name: "Добавить", exact: true }).click();
  await expect(box.getByText("Готово, план проверен заново.")).toBeVisible();
  expect(await asked(page, "account.register")).toMatchObject([
    { path: "/home/owner/.claude", kind: "api_key" },
  ]);
});

test("a found folder whose check failed is asked again before it is taken", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one browser takes the folder");
  const box = await openPlan(page, 390, {
    installed: true,
    account: false,
    found: "api_key",
    checks: "fail first",
  });
  await act(page, "foundMore");
  await box.getByRole("button", { name: "Добавить аккаунт" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  const key = accounts.getByRole("radio", {
    name: "Ключ API, оплата по использованию",
  });
  const folders = [
    { path: "/home/owner/.claude", said: "Не ответил" },
    { path: "/home/owner/work/.claude", said: "Вход не проверен" },
  ];
  for (const { path, said } of folders) {
    await accounts
      .getByRole("button", { name: `Проверить вход в папке ${path}` })
      .click();
    await expect(accounts.getByText(said, { exact: true })).toBeVisible();
  }
  for (const { path } of folders) {
    await accounts
      .getByRole("button", { name: `Добавить папку ${path}` })
      .click();
    await expect(key).toBeChecked();
    await accounts.getByRole("button", { name: "Отмена", exact: true }).click();
    await expect(key).toHaveCount(0);
  }
  expect(await asked(page, "account.register")).toEqual([]);
});

test("a late answer about a found folder leaves the form that was opened since", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one browser takes the folder");
  const box = await openPlan(page, 390, {
    installed: true,
    account: false,
    found: "api_key",
    checks: "wait",
  });
  await box.getByRole("button", { name: "Добавить аккаунт" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  await accounts
    .getByRole("button", { name: "Добавить папку /home/owner/.claude" })
    .click();
  await expect(accounts.getByText("Проверяем…", { exact: true })).toBeVisible();
  await accounts.getByRole("button", { name: "Новый аккаунт" }).click();
  const name = accounts.getByLabel("Название", { exact: true });
  await name.fill("Рабочий");

  await act(page, "answered");
  await expect(
    accounts.getByText("Вход выполнен", { exact: true }),
  ).toBeVisible();
  await expect(name).toHaveValue("Рабочий");
  expect(await asked(page, "account.register")).toEqual([]);
});

test("a plan that failed while an account was missing is asked again once the account is there", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one browser loses the plan");
  const box = await openPlan(page, 390, { installed: true, account: false });
  await box.getByRole("button", { name: "Добавить аккаунт" }).click();
  const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
  await accounts.getByRole("button", { name: "Новый аккаунт" }).click();
  await act(page, "planCut");
  await accounts.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(box.getByText("Ядро не вернуло план.")).toBeVisible();
  // The accounts stay open, so the sign-in can go on.
  await expect(accounts.getByText("Остался вход в аккаунт.")).toBeVisible();
  await expect(
    box.getByRole("button", { name: "Да, создать", exact: true }),
  ).toBeDisabled();

  const plans = (await asked(page, "project.plan")).length;
  await act(page, "planBack");
  await act(page, "signedIn");
  await expect(box.getByText("Готово, план проверен заново.")).toBeVisible();
  // One change, one question: the failure itself asked nothing.
  expect(await asked(page, "project.plan")).toHaveLength(plans + 1);
});

const longPaidDefault =
  "Платный аккаунт команды для работы над приложением и ежемесячными отчётами";

test(
  "ADE-914 Settings suggests a subscription over a paid default and accepts clearing the checkbox",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await addCoreBridge<Setup>(page, coreBridge, {
      scenario: {
        installed: true,
        account: false,
        paidDefault: longPaidDefault,
      },
    });
    await page.goto("/?section=settings&settings=accounts");
    const accounts = page.getByRole("region", {
      name: "Claude Code",
      exact: true,
    });
    await accounts
      .getByRole("button", {
        name: "Добавить аккаунт Claude Code",
        exact: true,
      })
      .click();
    await accounts
      .getByRole("button", { name: "Новый аккаунт", exact: true })
      .click();
    const form = accounts.locator("form");
    const makeDefault = form.getByRole("checkbox", {
      name: "Сделать аккаунтом по умолчанию",
    });
    const reason = `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`;
    await expect(makeDefault).toBeChecked();
    await expect(makeDefault).toHaveAccessibleDescription(reason);
    await expect(form.getByText(reason, { exact: true })).toBeVisible();
    await makeDefault.uncheck();
    await form.getByRole("button", { name: "Создать", exact: true }).click();
    await expect.poll(() => asked(page, "account.create")).toHaveLength(1);
    expect((await asked(page, "account.create"))[0]).not.toHaveProperty(
      "make_default",
    );
    await expect(
      accounts
        .locator(".account")
        .filter({ hasText: longPaidDefault })
        .getByText("По умолчанию", { exact: true }),
    ).toBeVisible();
  },
);

test(
  "ADE-914 the wizard keeps its offer after taking a signed-in folder in one press",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const box = await openPlan(page, 390, {
      installed: true,
      account: false,
      paidDefault: longPaidDefault,
      found: "claude.ai",
    });
    await box
      .locator(".wizard-problems")
      .getByRole("button", { name: "Войти", exact: true })
      .click();
    const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
    await accounts
      .getByRole("button", { name: "Добавить папку /home/owner/.claude" })
      .click();
    const offer = accounts.getByRole("button", {
      name: "Сделать по умолчанию: Claude Code 2",
      exact: true,
    });
    await expect(offer).toHaveAccessibleDescription(
      `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`,
    );
    expect((await asked(page, "account.register"))[0]).not.toHaveProperty(
      "make_default",
    );
    expect(await asked(page, "account.set_default")).toEqual([]);
    await offer.click();
    expect(await asked(page, "account.set_default")).toEqual([
      { account_id: "01a254bc-f780-7022-8000-664000000000" },
    ]);
    await expect(box.getByText("Готово, план проверен заново.")).toBeVisible();
  },
);

test(
  "ADE-914 folders picked on the desktop and found in Settings use the default checkbox",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const picked = "/home/owner/selected-account";
    await page.setViewportSize({ width: 1440, height: 900 });
    await addCoreBridge<Setup>(page, coreBridge, {
      scenario: {
        installed: true,
        account: false,
        paidDefault: longPaidDefault,
        found: "claude.ai",
        pickedFolder: picked,
      },
    });
    await page.goto("/?section=settings&settings=accounts");
    const accounts = page.getByRole("region", {
      name: "Claude Code",
      exact: true,
    });
    await accounts
      .getByRole("button", {
        name: "Добавить аккаунт Claude Code",
        exact: true,
      })
      .click();
    await accounts
      .getByRole("button", { name: "Добавить папку", exact: true })
      .click();
    const form = accounts.locator("form.accounts-form");
    const makeDefault = form.getByRole("checkbox", {
      name: "Сделать аккаунтом по умолчанию",
    });
    await expect(form.getByText(picked, { exact: true })).toBeVisible();
    await expect(makeDefault).toBeChecked();
    await form.getByRole("button", { name: "Отмена", exact: true }).click();

    await accounts
      .getByRole("button", { name: "Найдено: 1", exact: true })
      .click();
    await accounts
      .getByRole("button", { name: "Добавить папку /home/owner/.claude" })
      .click();
    await expect(makeDefault).toBeChecked();
    await expect(makeDefault).toHaveAccessibleDescription(
      `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`,
    );
    await form.getByRole("button", { name: "Добавить", exact: true }).click();
    await expect
      .poll(() => asked(page, "account.register"))
      .toMatchObject([
        {
          kind: "subscription",
          path: "/home/owner/.claude",
          make_default: true,
        },
      ]);
    await expect(
      accounts
        .locator(".account")
        .filter({ hasText: "Claude Code 2" })
        .getByText("По умолчанию", { exact: true }),
    ).toBeVisible();
  },
);

test(
  "ADE-914 the wizard account form can submit a subscription as the new default",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const box = await openPlan(page, 390, {
      installed: true,
      account: false,
      paidDefault: longPaidDefault,
    });
    await box
      .locator(".wizard-problems")
      .getByRole("button", { name: "Войти", exact: true })
      .click();
    const accounts = box.getByRole("region", { name: "Аккаунты Claude Code" });
    await accounts
      .getByRole("button", { name: "Новый аккаунт", exact: true })
      .click();
    const form = accounts.locator("form.accounts-form");
    const makeDefault = form.getByRole("checkbox", {
      name: "Сделать аккаунтом по умолчанию",
    });
    await expect(makeDefault).toBeChecked();
    await expect(makeDefault).toHaveAccessibleDescription(
      `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`,
    );
    await form.getByRole("button", { name: "Создать", exact: true }).click();
    await expect
      .poll(() => asked(page, "account.create"))
      .toMatchObject([{ kind: "subscription", make_default: true }]);
    await expect(
      accounts
        .locator(".account")
        .filter({ hasText: "Claude Code 2" })
        .getByText("По умолчанию", { exact: true }),
    ).toBeVisible();
  },
);

test(
  "ADE-914 the roles step keeps the one-press offer after a paid account was created",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge<Setup>(page, coreBridge, {
      scenario: {
        installed: true,
        account: false,
        found: "claude.ai",
        trackDefaults: true,
      },
    });
    await page.goto("/");
    await page.locator("[data-new-project]").click();
    const box = page.getByRole("region", { name: "Новый проект", exact: true });
    await box.getByLabel("Название", { exact: true }).fill("Магазин");
    const next = box.getByRole("button", { name: "Далее", exact: true });
    await next.click();
    await expect(
      box.getByRole("heading", { name: "Где лежит код?" }),
    ).toBeVisible();
    await next.click();
    await expect(
      box.getByRole("heading", { name: "Кто будет в команде?" }),
    ).toBeVisible();

    const row = box.locator('[data-agent="pm"]');
    await row.getByRole("button", { name: "Настроить: PM" }).click();
    await row
      .getByRole("button", { name: "Добавить аккаунт", exact: true })
      .click();
    const accounts = row.getByRole("region", { name: "Аккаунты Claude Code" });
    await accounts
      .getByRole("button", { name: "Новый аккаунт", exact: true })
      .click();
    await accounts
      .getByRole("radio", { name: "Ключ API, оплата по использованию" })
      .check();
    await accounts
      .getByRole("button", { name: "Создать", exact: true })
      .click();
    await expect(
      accounts.getByText("По умолчанию", { exact: true }),
    ).toBeVisible();

    await accounts
      .getByRole("button", { name: "Добавить папку /home/owner/.claude" })
      .click();
    const offer = accounts.getByRole("button", {
      name: "Сделать по умолчанию: Claude Code 2",
    });
    await expect(offer).toHaveAccessibleDescription(
      "Сейчас по умолчанию «Claude Code», этот аккаунт платный.",
    );
    expect((await asked(page, "account.register"))[0]).not.toHaveProperty(
      "make_default",
    );
    expect(await asked(page, "account.set_default")).toEqual([]);
    await offer.click();
    expect(await asked(page, "account.set_default")).toEqual([
      { account_id: "01a254bc-f780-7022-8000-664000000000" },
    ]);
    await expect(accounts).toHaveCount(0);
  },
);

test(
  "ADE-914 seeing paid billing while a form is open leaves an untouched unchecked choice clear",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge<Setup>(page, coreBridge, {
      scenario: { installed: true, account: true, trackDefaults: true },
    });
    await page.goto("/?section=settings&settings=accounts");
    const accounts = page.getByRole("region", {
      name: "Claude Code",
      exact: true,
    });
    await accounts
      .getByRole("button", {
        name: "Добавить аккаунт Claude Code",
        exact: true,
      })
      .click();
    await accounts
      .getByRole("button", { name: "Новый аккаунт", exact: true })
      .click();
    const form = accounts.locator("form");
    const choice = form.getByRole("checkbox", {
      name: "Сделать аккаунтом по умолчанию",
    });
    await expect(choice).not.toBeChecked();
    await act(page, "paidSignIn");
    await expect(choice).toHaveAccessibleDescription(
      "Сейчас по умолчанию «Рабочий», этот аккаунт платный.",
    );
    await expect(choice).not.toBeChecked();
    await form.getByRole("button", { name: "Создать", exact: true }).click();
    await expect.poll(() => asked(page, "account.create")).toHaveLength(1);
    expect((await asked(page, "account.create"))[0]).not.toHaveProperty(
      "make_default",
    );
  },
);

test(
  "ADE-914 switching the payment kind back to a subscription restores the checked offer",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge<Setup>(page, coreBridge, {
      scenario: {
        installed: true,
        account: false,
        paidDefault: longPaidDefault,
      },
    });
    await page.goto("/?section=settings&settings=accounts");
    const accounts = page.getByRole("region", {
      name: "Claude Code",
      exact: true,
    });
    await accounts
      .getByRole("button", {
        name: "Добавить аккаунт Claude Code",
        exact: true,
      })
      .click();
    await accounts
      .getByRole("button", { name: "Новый аккаунт", exact: true })
      .click();
    const form = accounts.locator("form");
    const choice = form.getByRole("checkbox", {
      name: "Сделать аккаунтом по умолчанию",
    });
    const reason = `Сейчас по умолчанию «${longPaidDefault}», этот аккаунт платный.`;
    await expect(choice).toBeChecked();
    await expect(choice).toHaveAccessibleDescription(reason);
    await form
      .getByRole("radio", { name: "Ключ API, оплата по использованию" })
      .check();
    await expect(choice).not.toBeChecked();
    await expect(form.getByText(reason, { exact: true })).toHaveCount(0);
    await form.getByRole("radio", { name: "Подписка", exact: true }).check();
    await expect(choice).toBeChecked();
    await expect(choice).toHaveAccessibleDescription(reason);
  },
);
