// ADE-418: what the permission row sends and says (control.md section 10).
import { afterEach, describe, expect, test, vi } from "vitest";
import { en } from "../i18n/en";
import type {
  Common_AdapterBinding,
  Common_AdapterHandover,
} from "../ipc/wire.generated";
import type { Language } from "../strings";
import type { RoleProfileValues } from "./role-permission";

async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [rows, errors, client, handover] = await Promise.all([
    import("./role-permission"),
    import("./errors"),
    import("../ipc/client"),
    import("./handover"),
  ]);
  return { ...rows, ...errors, ...client, ...handover };
}

afterEach(() => vi.unstubAllGlobals());

const texts = {
  ru: {
    next: "Применится при следующем запуске",
    qwen: "Qwen Code будет спрашивать разрешение, пока не доверяет этой папке.",
    blocked:
      "Настройки Claude Code на этом компьютере запрещают режим без запросов. Измените их или выберите «Как у агента».",
    launcher:
      "Полный доступ не работает с такой установкой Codex: рядом с файлом codex.cmd нет пакета npm. Установите Codex через npm или выберите «Как у агента».",
    resumeUnread:
      "adehq не удалось узнать права из настроек Codex, поэтому сессия не продолжена: в ней могли остаться прежние права. Попробуйте ещё раз или начните новую сессию.",
    full: "Права: Полный доступ",
    client: "Права: Как у агента",
    language: "Язык общения с вами: Русский",
  },
  en: {
    next: "Applies on next start",
    qwen: "Qwen Code will ask for permission until it trusts this folder.",
    blocked:
      "Claude Code settings on this computer forbid the no-prompt mode. Change them or choose “As the agent has it”.",
    launcher:
      "Full access does not work with this Codex installation: its codex.cmd file has no npm package beside it. Install Codex with npm or choose “As the agent has it”.",
    resumeUnread:
      "adehq could not read the permissions in Codex's settings, so the session was not resumed: it may still have the earlier ones. Try again or start a new session.",
    full: "Permissions: Full access",
    client: "Permissions: As the agent has it",
    language: "Language used with you: Russian",
  },
};

const none: RoleProfileValues = { language: null, permission: "default" };
const full: RoleProfileValues = { language: null, permission: "full" };
const both: RoleProfileValues = { language: "ru", permission: "full" };

const handover: Common_AdapterHandover = {
  id: "01a254bc-f780-7010-8010-5eed00000418",
  kind: "other_client",
  phase: "failed",
  phase_started_at: "2026-12-23T00:00:00.000Z",
  deadline_at: null,
  input_held: false,
  confirm: false,
  from: {
    generation: 1,
    client: "qwen_code",
    model: null,
    effort: null,
    account_id: null,
    session_id: null,
  },
  to: {
    generation: null,
    client: "codex",
    model: null,
    effort: null,
    account_id: null,
  },
  note: { state: "skipped", reason: "not_requested", bytes: null },
  parts: [],
  pack_sha256: null,
  pack_bytes: null,
  pack_kept: false,
  failure: null,
  running: "none",
  created_at: "2026-12-23T00:00:00.000Z",
  ended_at: "2026-12-23T00:00:01.000Z",
};

const agent = (
  client: Common_AdapterBinding["client"],
  profile?: Common_AdapterBinding["profile"],
): Pick<Common_AdapterBinding, "client" | "profile"> => ({
  client,
  ...(profile ? { profile } : {}),
});

test("a request carries only the values whose row shows another one", async () => {
  const { profilePatch } = await load("en");
  expect(profilePatch("codex", none, {})).toEqual({});
  expect(profilePatch("codex", full, { permission: "full" })).toEqual({});
  expect(profilePatch("codex", none, { permission: "full" })).toEqual({
    profile: { permission: "full" },
  });
  expect(profilePatch("codex", both, { permission: "default" })).toEqual({
    profile: { permission: "default" },
  });
  // A new language leaves the saved full access out of the request.
  expect(profilePatch("codex", full, { language: "ru" })).toEqual({
    profile: { answer_language: "ru" },
  });
  expect(
    profilePatch("codex", none, { language: "ru", permission: "full" }),
  ).toEqual({ profile: { answer_language: "ru", permission: "full" } });
});

test("OpenCode takes full access as the others do", async () => {
  const { profilePatch, shownPermission } = await load("en");
  expect(shownPermission("open_code2", "default", "full")).toBe("full");
  expect(profilePatch("open_code2", none, { permission: "full" })).toEqual({
    profile: { permission: "full" },
  });
  expect(profilePatch("open_code2", full, {})).toEqual({});
  expect(profilePatch("open_code2", full, { permission: "default" })).toEqual({
    profile: { permission: "default" },
  });
});

test("Codex says that its own sandbox goes too", async () => {
  const { fullAccessLines } = await load("en");
  expect(fullAccessLines("claude_code")).toHaveLength(1);
  const [general, codex, ...more] = fullAccessLines("codex");
  expect(general).toBe(en.rolePermission.fullNote("Codex"));
  expect(fullAccessLines("qwen_code")[0]).toBe(
    en.rolePermission.fullNote("Qwen Code"),
  );
  expect(codex).toContain("Codex's own sandbox");
  expect(more).toEqual([]);
});

test("the header marks what the running agent was launched with", async () => {
  const { marksFullAccess } = await load("en");
  const asked = { answer_language: null, permission: "full" } as const;
  const language = { answer_language: "ru" } as const;
  for (const state of ["starting", "running"] as const) {
    expect(marksFullAccess({ state }, agent("codex", asked), "default")).toBe(
      true,
    );
    // The record names no permission: the launch passed none.
    for (const profile of [undefined, language])
      expect(marksFullAccess({ state }, agent("codex", profile), "full")).toBe(
        false,
      );
  }
  for (const state of ["exited", "lost", "closed"] as const) {
    expect(marksFullAccess({ state }, agent("codex", asked), "default")).toBe(
      false,
    );
    expect(marksFullAccess({ state }, agent("codex"), "full")).toBe(true);
  }
  const openCode = agent("open_code2", asked);
  for (const state of ["running", "exited"] as const)
    expect(marksFullAccess({ state }, openCode, "full")).toBe(true);
});

test.each([
  ["ru", "Полный доступ", "Права как у агента"],
  ["en", "Full access", "Permissions as the agent has them"],
] as const)(
  "the chip in %s names a role that differs from the setting",
  async (lang, fullAccess, asClient) => {
    const { permissionMark } = await load(lang);
    const asked = { answer_language: null, permission: "full" } as const;
    const stopped = { state: "exited" } as const;
    const running = { state: "running" } as const;
    const codex = agent("codex");
    expect(permissionMark(stopped, codex, "full", "default")).toBe(fullAccess);
    expect(permissionMark(stopped, codex, "default", "full")).toBe(asClient);
    expect(permissionMark(stopped, codex, "full", "full")).toBeUndefined();
    expect(
      permissionMark(stopped, codex, "default", "default"),
    ).toBeUndefined();
    // A running agent is judged by its launch, not by what was saved since.
    expect(permissionMark(running, codex, "full", "full")).toBe(asClient);
    expect(
      permissionMark(running, agent("codex", asked), "default", "full"),
    ).toBeUndefined();
    // An older core has no setting, which is the client's own mode.
    expect(permissionMark(stopped, codex, "full")).toBe(fullAccess);
    const openCode = agent("open_code2", asked);
    expect(permissionMark(running, openCode, "full", "default")).toBe(
      fullAccess,
    );
    expect(permissionMark(running, openCode, "full", "full")).toBeUndefined();
  },
);

test("a form opens on what the core gives a new role", async () => {
  const { newRoleProfile, profilePatch } = await load("en");
  expect(newRoleProfile("codex", "full")).toEqual(full);
  expect(newRoleProfile("open_code2", "full")).toEqual(full);
  expect(newRoleProfile("codex")).toEqual(none);
  const saved = newRoleProfile("codex", "full");
  expect(profilePatch("codex", saved, {})).toEqual({});
  expect(profilePatch("codex", saved, { permission: "default" })).toEqual({
    profile: { permission: "default" },
  });
});

describe.each(["ru", "en"] as const)("the lines in %s", (lang) => {
  const words = texts[lang];

  test("the role's menu says when the value works and why it does not", async () => {
    const { savedPermissionNote } = await load(lang);
    const running = { answer_language: null, permission: "full" } as const;
    expect(savedPermissionNote(agent("codex"), none)).toBeUndefined();
    expect(savedPermissionNote(agent("codex", running), full)).toBeUndefined();
    expect(savedPermissionNote(agent("codex"), full)).toBe(words.next);
    expect(savedPermissionNote(agent("codex", running), none)).toBe(words.next);
    expect(savedPermissionNote(agent("open_code2"), none)).toBeUndefined();
    expect(savedPermissionNote(agent("open_code2"), full)).toBe(words.next);
  });

  test("a running Qwen Code may ask only while folder trust is off", async () => {
    const { fullAccessLines, runningTrustNote } = await load(lang);
    const launched = { answer_language: null, permission: "full" } as const;
    const note = (
      state: "running" | "exited",
      client: Common_AdapterBinding["client"],
      profile: Common_AdapterBinding["profile"],
      saved: "full" | "default",
      off = true,
    ) => runningTrustNote({ state }, agent(client, profile), saved, off);
    expect(fullAccessLines("qwen_code", true)[1]).toBe(words.qwen);
    expect(note("running", "qwen_code", launched, "full")).toBe(words.qwen);
    // The setting is on, no agent runs, or it was not launched with full access.
    expect(fullAccessLines("qwen_code", false)).toHaveLength(1);
    expect(
      note("running", "qwen_code", launched, "full", false),
    ).toBeUndefined();
    expect(note("exited", "qwen_code", launched, "full")).toBeUndefined();
    expect(note("running", "qwen_code", undefined, "full")).toBeUndefined();
    // Beside "As the agent has it" the sentence would be about another launch.
    expect(note("running", "qwen_code", launched, "default")).toBeUndefined();
    for (const client of ["claude_code", "codex", "antigravity"] as const) {
      expect(fullAccessLines(client, true)).not.toContain(words.qwen);
      expect(note("running", client, launched, "full")).toBeUndefined();
    }
  });

  test("the pack confirmation shows full access before the start", async () => {
    const { launchProfileLines } = await load(lang);
    expect(launchProfileLines("codex", none, undefined)).toEqual([]);
    expect(launchProfileLines("codex", both, undefined)).toEqual([
      words.full,
      words.language,
    ]);
    expect(
      launchProfileLines("codex", full, { permission: "default" }),
    ).toEqual([words.client]);
    expect(launchProfileLines("open_code2", both, undefined)).toEqual([
      words.full,
      words.language,
    ]);
  });

  test.each([
    ["permission_profile_blocked", "claude_code", words.blocked],
    ["permission_profile_launcher", "codex", words.launcher],
    ["permission_resume_unread", "codex", words.resumeUnread],
  ] as const)(
    "a launch refused with %s says why, after a handover too",
    async (what, client, line) => {
      const { CoreError, describeError, failureLines } = await load(lang);
      const refused = new CoreError({
        code: "unsupported",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details: { what, client },
      });
      expect(describeError(refused).text).toBe(line);
      const failure = {
        code: "unsupported",
        phase: "starting",
        reason: what,
      } as const;
      expect(failureLines({ ...handover, failure })).toContain(line);
    },
  );
});
