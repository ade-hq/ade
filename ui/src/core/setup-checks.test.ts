import { describe, expect, it } from "vitest";
import type { Common_EnvInfo, Common_Grant } from "../ipc/wire.generated";
import { setupCopy } from "./setup-checks-copy";
import {
  clientResult,
  foundPrograms,
  hasSetupGrant,
  refreshedGit,
  reportedGit,
  setupPlatform,
} from "./setup-checks";

describe("first-run checks", () => {
  it("distinguishes missing clients from an unsupported or empty reply", () => {
    expect(clientResult([{ installed: false }])).toBe("missing");
    expect(clientResult([{ installed: false, launch_available: false }])).toBe(
      "unavailable",
    );
    expect(clientResult([])).toBe("unknown");
    expect(clientResult([{ installed: false }, { installed: true }])).toBe(
      "ready",
    );
  });

  it("names the program of a client that is there and cannot start", () => {
    const codex = { client: "codex", installed: true } as const;
    const path = "C:\\Мои программы\\npm\\codex.cmd";
    expect(foundPrograms([{ ...codex, program: path }])).toEqual([
      { client: "codex", path, starts: true },
    ]);
    const broken = { ...codex, installed: false, program: path };
    expect(foundPrograms([broken])).toEqual([
      { client: "codex", path, starts: false },
    ]);
    expect(foundPrograms([{ ...broken, program: null }])).toEqual([]);
    for (const copy of Object.values(setupCopy)) {
      const troubleshooting = /node\.exe --version.*Node\.js.*npm/;
      const named = copy.clientCannotStart("Codex");
      expect(named).toMatch(troubleshooting);
      expect(copy.clientCannotStart(undefined)).toMatch(troubleshooting);
      expect(named).toContain("Codex");
    }
  });

  it("tells a client that cannot start from one that is not there", () => {
    const starts = { installed: true, program: "C:\\npm\\codex.cmd" };
    const broken = { ...starts, installed: false };
    const absent = { installed: false, program: null };
    expect(clientResult([absent])).toBe("missing");
    expect(clientResult([absent, broken])).toBe("cannotStart");
    expect(clientResult([starts])).toBe("ready");
    expect(clientResult([broken, starts])).toBe("ready");
    // A client ADE cannot launch does not decide for those it can.
    expect(clientResult([absent, { ...broken, launch_available: false }])).toBe(
      "missing",
    );
    expect(setupCopy.ru.state.cannotStart).toBe("Не запускается");
    expect(setupCopy.en.state.cannotStart).toBe("Does not start");
  });

  it("requires an all-scope grant for the specific host read", () => {
    const grants: Common_Grant[] = [
      { ops: ["account.list"], scope: { kind: "all" } },
      {
        ops: ["*"],
        scope: {
          kind: "project",
          project_id: "01a254bc-f780-7000-8000-5eed00000001",
        },
      },
    ];
    expect(hasSetupGrant(grants, "account.list")).toBe(true);
    expect(hasSetupGrant(grants, "account.detect")).toBe(false);
    expect(hasSetupGrant(grants, "core.reload_environment")).toBe(false);
  });

  it("labels the status snapshot without inferring a missing Git binary", () => {
    expect(reportedGit({ available: false, version: null }, "linux")).toBe(
      "reportedUnavailable",
    );
    expect(reportedGit({ available: true, version: null }, "macos")).toBe(
      "reportedReady",
    );
    expect(reportedGit({ available: false, version: null }, "windows")).toBe(
      "unavailable",
    );
    expect(reportedGit(undefined, "linux")).toBe("unknown");
  });

  it("confirms fresh Git only against the environment returned by the refresh", () => {
    const before: Common_EnvInfo = {
      source: "login_shell",
      warning: null,
      read_at: "2026-01-01T00:00:01.000Z",
    };
    const after = { ...before, read_at: "2026-01-01T00:00:02.000Z" };
    const available = { available: true, version: "git version 2.50.0" };
    expect(refreshedGit(available, before, after, after)).toBe("ready");
    expect(refreshedGit(available, undefined, after, after)).toBe("unknown");
    expect(refreshedGit(available, before, undefined, after)).toBe("unknown");
    expect(refreshedGit(available, before, after, undefined)).toBe("unknown");
    expect(refreshedGit(undefined, before, after, after)).toBe("unknown");
    expect(refreshedGit(available, before, after, before)).toBe("unknown");
    expect(refreshedGit(available, before, before, before)).toBe("unknown");
    expect(
      refreshedGit(available, before, { ...after, warning: "fallback" }, after),
    ).toBe("unknown");
    expect(
      refreshedGit({ available: false, version: null }, before, after, after),
    ).toBe("unavailable");
  });

  it("accepts only the supervisor's nonfatal profile output on a matching login-shell refresh", () => {
    const before: Common_EnvInfo = {
      source: "login_shell",
      warning: null,
      read_at: "2026-01-01T00:00:01.000Z",
    };
    const after = {
      ...before,
      read_at: "2026-01-01T00:00:02.000Z",
      warning: "The login-shell profile wrote output",
    };
    const available = { available: true, version: "git version 2.50.0" };
    expect(refreshedGit(available, before, after, after)).toBe("ready");
    expect(
      refreshedGit(available, before, after, { ...after, warning: null }),
    ).toBe("unknown");
    for (const warning of [null, after.warning]) {
      const inherited = { ...after, source: "inherited" as const, warning };
      expect(refreshedGit(available, before, inherited, inherited)).toBe(
        "unknown",
      );
      expect(refreshedGit(available, before, after, inherited)).toBe("unknown");
    }
    const failed = {
      ...after,
      warning: after.warning + ". The login-shell probe timed out",
    };
    expect(refreshedGit(available, before, failed, failed)).toBe("unknown");
  });

  it("uses host-neutral guidance for handheld user agents", () => {
    expect(setupPlatform("X11; Linux x86_64")).toBe("linux");
    expect(setupPlatform("Macintosh; Intel Mac OS X")).toBe("macos");
    expect(setupPlatform("Windows NT 10.0; Win64; x64")).toBe("windows");
    expect(setupPlatform("Linux; Android")).toBe("other");
    expect(setupPlatform("iPhone; CPU iPhone OS like Mac OS X")).toBe("other");
  });
});
