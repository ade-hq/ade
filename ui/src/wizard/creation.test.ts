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
import { canDeferStarts, draftArgs, problemText, roleDetail } from "./creation";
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

test("each kind of role gets its introduction in the interface's language", () => {
  for (const chosen of languages) {
    use(chosen);
    const texts = catalogs[chosen].wizard.introductions;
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
    const texts = catalogs[chosen].wizard.introductions;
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
