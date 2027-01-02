// The first message of each role a creation makes (projects.md 1.1): a wrong
// answer here starts a role that knows none of its commands, or sends a text
// the person has changed or emptied.
import { flush } from "solid-js";
import { afterEach, expect, test } from "vitest";
import {
  catalogs,
  language,
  languages,
  setLanguage,
  type Language,
} from "../strings";
import {
  accountsToName,
  canDeferStarts,
  deferHint,
  draftArgs,
  fullList,
  problemText,
  roleDetail,
} from "./creation";
import type { Common_Account } from "../ipc/wire.generated";
import { emptyDraft, newPick, type AddedRole, type Draft } from "./draft";

/** Solid applies a write at its next flush; the window reaches it by itself. */
function use(chosen: Language) {
  setLanguage(chosen);
  flush();
}

const before = language();
afterEach(() => use(before));

const added = (
  introduction: AddedRole["introduction"],
  prompt: string | null = null,
): AddedRole => ({
  area: introduction === "worker" ? "design" : "other",
  name: introduction === "worker" ? "" : "Checks",
  reason: "queue",
  introduction,
  pick: { ...newPick(), prompt },
});

const prompts = (patch: Partial<Draft>, control = true) =>
  draftArgs(
    { ...emptyDraft, title: "Shop", folder: "shop", ...patch },
    control,
  ).roles.map((role) => role.prompt);

test("deferring creation changes only which roles start", () => {
  const agents = {
    ...emptyDraft.agents,
    agent: {
      ...newPick(),
      client: "codex" as const,
      model: "gpt-5.5",
      prompt: "My introduction",
    },
    pm: { ...newPick(), model: "sonnet", prompt: "My first task" },
  };
  for (const mode of ["single", "team"] as const) {
    for (const code of ["new", "clone", "existing"] as const) {
      const draft = {
        ...emptyDraft,
        mode,
        code,
        agents,
        source: "/project/existing",
        cloneUrl: "https://example.invalid/source.git",
        added: [added("reviewer")],
      };
      const usual = draftArgs(draft, true);
      const deferred = draftArgs({ ...draft, deferStart: true }, true);
      expect(usual.roles[0]?.start).toBe("now");
      expect(deferred).toEqual({
        ...usual,
        roles: usual.roles.map((role) => ({ ...role, start: "later" })),
      });
    }
  }
});

test("only account and installation problems for a role starting now allow deferral", () => {
  const roles = [
    {
      key: "pm",
      title: "PM",
      client: "claude_code",
      account_id: null,
      start: "now",
    },
  ] as const;
  for (const code of [
    "no_account",
    "account_unusable",
    "client_not_installed",
  ]) {
    const problem = { code, pointer: "/roles/0/account_id", details: {} };
    expect(canDeferStarts({ problems: [problem], roles: [...roles] })).toBe(
      true,
    );
    for (const blocker of [
      "project_key_taken",
      "folder_not_empty",
      "unavailable",
    ])
      expect(
        canDeferStarts({
          problems: [problem, { code: blocker, details: {} }],
          roles: [...roles],
        }),
      ).toBe(false);
  }
});

test("each kind of role gets its English introduction in both interfaces", () => {
  for (const chosen of languages) {
    use(chosen);
    const texts = catalogs.en.wizard.introductions;
    expect(prompts({ added: [added("worker"), added("reviewer")] })).toEqual([
      texts.pm,
      texts.lead,
      texts.worker,
      texts.reviewer,
    ]);
  }
});

test("a changed text replaces the introduction and an emptied one sends nothing", () => {
  const agents = {
    ...emptyDraft.agents,
    pm: { ...newPick(), prompt: " Only plan " },
    lead: { ...newPick(), prompt: " \n " },
  };
  const { roles } = draftArgs(
    { ...emptyDraft, agents, added: [added("worker", "")] },
    true,
  );
  expect(roles[0]?.prompt).toBe("Only plan");
  expect(roles[1]).not.toHaveProperty("prompt");
  expect(roles[2]).not.toHaveProperty("prompt");
});

test("a core without role control gets only a text the person wrote", () => {
  const all = [added("worker"), added("reviewer")];
  expect(prompts({ added: all }, false)).toEqual([
    undefined,
    undefined,
    undefined,
    undefined,
  ]);
  const agents = {
    ...emptyDraft.agents,
    pm: { ...newPick(), prompt: "Only plan" },
  };
  expect(prompts({ agents }, false)).toEqual(["Only plan", undefined]);
});

test("the single agent starts without a first message", () => {
  const { roles } = draftArgs({ ...emptyDraft, mode: "single" }, true);
  expect(roles).toHaveLength(1);
  expect(roles[0]).not.toHaveProperty("prompt");
});

test("the plan says which role starts with a first message", () => {
  const role = {
    key: "pm",
    title: "PM",
    client: "claude_code",
    account_id: null,
    start: "now",
  } as const;
  use("en");
  expect(roleDetail(role, [])).toBe(
    "Claude Code, default model, account chosen at the start, starts at once",
  );
  expect(roleDetail({ ...role, prompt_sha256: "5eed" }, [])).toBe(
    "Claude Code, default model, account chosen at the start, starts at once; with a first task",
  );
});

test("an introduction is short, and all its commands stand where the parser check reads them", () => {
  const commands = (text: string) =>
    [...text.matchAll(/`(ade [^`]+)`/g)].map((match) => match[1]);
  const { en, ru } = catalogs;
  for (const kind of ["pm", "lead", "worker", "reviewer"] as const) {
    const texts = [en, ru].map((catalog) => catalog.wizard.introductions[kind]);
    for (const text of texts) {
      expect(text.split(/\s+/).length, kind).toBeLessThan(250);
      // The check in crates/ade-core/src/cli reads what is between backticks.
      expect(text.replace(/`[^`]*`/g, ""), kind).not.toMatch(/\bade\b/);
      expect(text, kind).toContain("AGENTS.md");
    }
    expect(commands(texts[0]!), kind).toEqual(commands(texts[1]!));
  }
});

const single = (prompt: string | null, control = true) =>
  draftArgs(
    {
      ...emptyDraft,
      mode: "single",
      agents: { ...emptyDraft.agents, agent: { ...newPick(), prompt } },
    },
    control,
  ).roles;

test("the single agent is introduced with the commands only where the core takes them", () => {
  for (const chosen of languages) {
    use(chosen);
    const texts = catalogs.en.wizard.introductions;
    expect(single(null)[0]?.introduction).toBe(texts.agent);
    expect(single(null, false)[0]?.introduction).toBe(texts.agentPlain);
  }
});

test("the single agent gets the person's own introduction, and none when it is emptied", () => {
  for (const control of [true, false]) {
    expect(single(" Speak briefly ", control)[0]?.introduction).toBe(
      "Speak briefly",
    );
    expect(single(" \n ", control)[0]).not.toHaveProperty("introduction");
  }
});

test("a team sends no introduction of a single agent", () => {
  const agents = {
    ...emptyDraft.agents,
    agent: { ...newPick(), prompt: "Speak briefly" },
  };
  const { roles } = draftArgs({ ...emptyDraft, agents }, true);
  for (const role of roles) expect(role).not.toHaveProperty("introduction");
});

test("the single agent's two texts differ by the commands alone and fit the core's limit", () => {
  const commands = (text: string) =>
    [...text.matchAll(/`(ade [^`]+)`/g)].map((match) => match[1]);
  const { en, ru } = catalogs;
  for (const { wizard } of [en, ru]) {
    const { agent, agentPlain } = wizard.introductions;
    // 4,000 is the core's limit (projects.md 1.2).
    expect(agent.length).toBeLessThan(4_000);
    // The check in crates/ade-core/src/cli reads what is between backticks.
    expect(agent.replace(/`[^`]*`/g, "")).not.toMatch(/\bade\b/);
    expect(agentPlain).not.toMatch(/`|\bade\b/);
    expect(agentPlain).toContain("AGENTS.md");
    for (const line of agentPlain.split("\n")) expect(agent).toContain(line);
  }
  const listed = commands(en.wizard.introductions.agent);
  expect(listed).toContain("ade context");
  expect(commands(ru.wizard.introductions.agent)).toEqual(listed);
});

test("a client without a default account is not said to have no account", () => {
  const problem = (reason?: string) =>
    problemText({
      code: "no_account",
      pointer: "/roles/0/account_id",
      details: { client: "codex", ...(reason ? { reason } : {}) },
    });
  for (const chosen of languages) {
    use(chosen);
    const words = catalogs[chosen];
    expect(problem("no_default")).toBe(words.core.noDefaultAccount);
    expect(problem()).toBe(words.wizard.core.problem.noAccount("Codex"));
  }
});

/** The refusal of the accounts that a new project will work on (projects.md 2.1). */
const refusedByList = (reason: string, retry_at: string | null) => ({
  code: "no_account" as const,
  pointer: "/roles/0/account_id",
  details: {
    client: "claude_code",
    reason: "no_eligible_option",
    retry_at,
    candidates: [
      { account_id: "listed", client: "claude_code", reasons: [reason] },
    ],
  },
});
const pm = {
  key: "pm",
  title: "PM",
  client: "claude_code" as const,
  account_id: null,
  start: "now" as const,
};

test("a list that is only full says when, and one without an account does not", () => {
  const until = "2027-01-04T02:00:00.000Z";
  for (const chosen of languages) {
    use(chosen);
    const words = catalogs[chosen].wizard.core;
    const full = refusedByList("vendor_limit_reached", until);
    expect(problemText(full, [], pm)).toBe(words.problem.listFull("PM"));
    expect(deferHint(fullList({ problems: [full], roles: [pm] }))).toBe(
      words.deferStart.hintFull("PM", until),
    );
    const none = refusedByList("no_account_in_plan", null);
    expect(problemText(none, [], pm)).toBe(
      words.problem.listNone("PM", "Claude Code"),
    );
    expect(deferHint(fullList({ problems: [none], roles: [pm] }))).toBe(
      words.deferStart.hint,
    );
  }
});

test("an account to name says that it is paid or full, and only the role's program is offered", () => {
  const account = (
    id: string,
    kind: Common_Account["kind"],
    client = "claude_code",
  ) =>
    ({
      id,
      label: id,
      kind,
      client,
      sign_in: { state: "signed_in", method: "claude.ai" },
    }) as Common_Account;
  use("en");
  const problem = refusedByList("vendor_limit_reached", null);
  const offered = accountsToName(problem, "claude_code", [
    account("listed", "subscription"),
    account("spare", "subscription"),
    account("key", "api_key"),
    account("other", "subscription", "codex"),
  ]);
  expect(offered).toEqual([
    {
      value: "listed",
      label: "listed",
      hint: catalogs.en.core.launchAccount.reasons.limit,
    },
    { value: "spare", label: "spare" },
    { value: "key", label: "key", hint: catalogs.en.accounts.kind.api_key },
  ]);
  // Without a list the client itself has no account, and there is none to name.
  expect(
    accountsToName(
      { ...problem, details: { client: "claude_code" } },
      "claude_code",
      [account("spare", "subscription")],
    ),
  ).toEqual([]);
});

test("an account that can charge extra is named, and nobody says that none is available", () => {
  const until = "2027-01-04T02:00:00.000Z";
  const listed = {
    id: "listed",
    label: "Claude 1",
    kind: "subscription",
    client: "claude_code",
    overage: "possible",
    sign_in: { state: "signed_in", method: "claude.ai" },
  } as Common_Account;
  for (const chosen of languages) {
    use(chosen);
    const words = catalogs[chosen];
    const { wizard, accounts } = words;
    const charged = refusedByList("metered", null);
    const line = accounts.extraCharges.charged(["Claude 1"]);
    expect(problemText(charged, [listed], pm)).toBe(line);
    expect(
      deferHint(fullList({ problems: [charged], roles: [pm] }, [listed])),
    ).toBe(wizard.core.deferStart.hintCharged("PM"));
    // A project with one agent does not call it by the title in its tab.
    const agent = { ...pm, key: "agent", title: "Agent" };
    expect(
      deferHint(fullList({ problems: [charged], roles: [agent] }, [listed])),
    ).toBe(wizard.core.deferStart.hintCharged());
    expect(accountsToName(charged, "claude_code", [listed])).toEqual([
      {
        value: "listed",
        label: "Claude 1",
        hint: accounts.extraCharges.mark,
      },
    ]);
    // Another one is only full: the person can act on this one now, so only it is named.
    charged.details.candidates.push({
      account_id: "full",
      client: "claude_code",
      reasons: ["vendor_limit_reached"],
    });
    charged.details.retry_at = until;
    expect(problemText(charged, [listed], pm)).toBe(line);
  }
});

test("a refusal names the account that starts once the person chooses it, if the window knows it", () => {
  const known = {
    id: "own",
    label: "Claude 1",
    kind: "subscription",
    client: "qwen_code",
    overage: "none",
    sign_in: { state: "signed_in", method: null },
  } as Common_Account;
  const problem = (reason: string, by_hand: string) => {
    const refused = refusedByList(reason, null);
    return { ...refused, details: { ...refused.details, by_hand } };
  };
  const said = {
    ru: "Агента можно запустить на «Claude 1», если выбрать этот аккаунт вручную.",
    en: "The agent can start on “Claude 1” if you choose this account by hand.",
  };
  for (const chosen of languages) {
    use(chosen);
    const { wizard, accounts } = catalogs[chosen];
    const none = wizard.core.problem.listNone("PM", "Claude Code");
    const full = wizard.core.problem.listFull("PM");
    const show = (reason: string, by_hand: string, one = known) =>
      problemText(problem(reason, by_hand), [one], pm);
    expect(show("billing_unverified", "own")).toBe(`${none} ${said[chosen]}`);
    expect(show("vendor_limit_reached", "own")).toBe(`${full} ${said[chosen]}`);
    expect(show("billing_unverified", "gone")).toBe(none);
    // The line about extra charges names its account itself.
    const listed = { ...known, id: "listed", client: "claude_code" } as const;
    expect(
      show("metered", "listed", {
        ...listed,
        overage: "possible",
        sign_in: { ...known.sign_in, method: "claude.ai" },
      }),
    ).toBe(accounts.extraCharges.charged(["Claude 1"]));
    // So does the line about a token, whatever the person said of extra charges.
    for (const overage of ["unknown", "none"] as const) {
      const token = {
        ...listed,
        overage,
        sign_in: { ...known.sign_in, method: "oauth_token" },
      };
      const reason = overage === "none" ? "billing_unverified" : "metered";
      expect(show(reason, "listed", token)).toBe(
        accounts.extraCharges.byToken(["Claude 1"]),
      );
      const [row] = accountsToName(problem(reason, "listed"), "claude_code", [
        token,
      ]);
      expect(row).toEqual({ value: "listed", label: "Claude 1" });
    }
  }
});
