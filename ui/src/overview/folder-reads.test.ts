import { describe, expect, it } from "vitest";
import { CoreError, type CoreClient } from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import { readsCommits } from "./folder-changes";
import { readInOrder, type Outcome } from "./folder-reads";

type Look = { head: string | null };
type Answer = Look | CoreError;

const at = (head: string | null): Look => ({ head });

const refusal = (
  code: CoreError["code"],
  details: Record<string, unknown> = {},
) =>
  new CoreError({
    code,
    message: "Refused",
    retryable: false,
    admitted: false,
    details,
  } as CoreError["payload"]);

/** The core's answers in turn, and everything that happened in its order. */
function folder(answers: { changes?: Answer[]; commits?: Answer[] }) {
  const log: string[] = [];
  const group = (name: "changes" | "commits") => ({
    ask: async () => {
      log.push(`ask ${name}`);
      // An answer never comes in the same step as the question.
      await Promise.resolve();
      const answer = answers[name]?.shift();
      if (!answer || answer instanceof CoreError) throw answer;
      return answer;
    },
    show: (outcome: Outcome<Look>) => {
      log.push(
        `${name} ${"look" in outcome ? outcome.look.head : outcome.issue}`,
      );
    },
  });
  const changes = group("changes");
  const commits = group("commits");
  return {
    log,
    ask: { changes: changes.ask, commits: commits.ask },
    show: { changes: changes.show, commits: commits.show },
  };
}

const always = () => true;

describe("the two reads of a folder", () => {
  it("go one after the other", async () => {
    const { log, ask, show } = folder({
      changes: [at("a")],
      commits: [at("a")],
    });
    await readInOrder("changes", ask, show, always);
    expect(log).toEqual([
      "ask changes",
      "changes a",
      "ask commits",
      "commits a",
    ]);
  });

  it("repeat the changes once when the agent committed in between", async () => {
    const { log, ask, show } = folder({
      changes: [at("a"), at("c"), at("d")],
      commits: [at("b"), at("d")],
    });
    await readInOrder("changes", ask, show, always);
    expect(log).toEqual([
      "ask changes",
      "changes a",
      "ask commits",
      "commits b",
      "ask changes",
      "changes c",
    ]);
  });

  it("notice the first commit of a folder too", async () => {
    const { log, ask, show } = folder({
      changes: [at(null), at("a")],
      commits: [at("a")],
    });
    await readInOrder("changes", ask, show, always);
    expect(log.slice(-2)).toEqual(["ask changes", "changes a"]);
  });

  it("leave the changes alone when only the commits are asked for", async () => {
    const { log, ask, show } = folder({ commits: [at("a")] });
    await readInOrder("commits", ask, show, always, "a");
    expect(log).toEqual(["ask commits", "commits a"]);
  });

  it("bring the changes up to the commits when these are newer", async () => {
    const { log, ask, show } = folder({
      changes: [at("b")],
      commits: [at("b")],
    });
    await readInOrder("commits", ask, show, always, "a");
    expect(log).toEqual([
      "ask commits",
      "commits b",
      "ask changes",
      "changes b",
    ]);
  });

  it.each([
    ["gone", refusal("not_found")],
    ["gone", refusal("conflict", { state: "missing" })],
    ["creating", refusal("conflict", { state: "creating" })],
    ["removing", refusal("conflict", { state: "removing" })],
    ["failedFolder", refusal("conflict", { state: "failed" })],
    ["denied", refusal("permission_denied")],
    ["older", refusal("unknown_op")],
  ])("stop at a reason for both: %s", async (issue, answer) => {
    const { log, ask, show } = folder({ changes: [answer] });
    await readInOrder("changes", ask, show, always);
    expect(log).toEqual(["ask changes", `changes ${issue}`]);
  });

  it.each([
    ["queueBusy", refusal("timeout", { what: "repo_queue" })],
    ["slow", refusal("timeout", { what: "git" })],
    ["tooMany", refusal("too_many_requests")],
    ["moved", refusal("conflict", { reason: "changed" })],
    ["readError", refusal("git_failed")],
  ])("go on after a reason of the first alone: %s", async (issue, answer) => {
    const { log, ask, show } = folder({
      changes: [answer],
      commits: [at("a")],
    });
    await readInOrder("changes", ask, show, always);
    // Nothing is known about the first one's commit, so it is not older.
    expect(log).toEqual([
      "ask changes",
      `changes ${issue}`,
      "ask commits",
      "commits a",
    ]);
  });

  it("let the first group say that the folder went away", async () => {
    const { log, ask, show } = folder({
      changes: [at("a"), refusal("not_found")],
      commits: [refusal("not_found")],
    });
    await readInOrder("changes", ask, show, always);
    expect(log.slice(-2)).toEqual(["ask changes", "changes gone"]);
  });

  it("ask and show nothing more once another folder is chosen", async () => {
    for (const steps of [0, 1]) {
      const { log, ask, show } = folder({
        changes: [at("a")],
        commits: [at("b")],
      });
      let left = steps;
      await readInOrder("changes", ask, show, () => left-- > 0);
      expect(log).toEqual(
        steps ? ["ask changes", "changes a", "ask commits"] : ["ask changes"],
      );
    }
  });

  it("are one when the core cannot tell the commits", async () => {
    const { log, ask, show } = folder({ changes: [at("a")] });
    await readInOrder("changes", { changes: ask.changes }, show, always);
    expect(log).toEqual(["ask changes", "changes a"]);
  });
});

describe("the commits can be asked for", () => {
  const project = "project-a";
  const client = (features: string[], ops: string[]) =>
    ({
      welcome: {
        ...fixtureWelcome,
        features,
        grants: [{ scope: { kind: "project", project_id: project }, ops }],
      },
    }) as unknown as CoreClient;
  const feature = "worktree_commits";
  const op = "worktree.commits";

  it("with the feature and the right in this project", () => {
    expect(readsCommits(client([feature], [op]), project)).toBe(true);
    expect(readsCommits(client([feature], ["*"]), project)).toBe(true);
    expect(readsCommits(client([feature], [op]), "project-b")).toBe(false);
    expect(readsCommits(client([feature], ["worktree.changes"]), project)).toBe(
      false,
    );
    expect(readsCommits(client(["worktree_changes"], ["*"]), project)).toBe(
      false,
    );
    expect(readsCommits(undefined, project)).toBe(false);
  });
});
