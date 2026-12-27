// What a start without a chosen account comes to: the project's plan, and the
// answer that hangs on the plan's mode.
import { fromPlanReader } from "../accounts/plan-read-probe";
import type { AccountActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";

type Reads = Pick<AccountActions, "getPlan" | "previewPlan" | "resolve">;
type StartAnswer =
  | { preview: Result<"account.plan.preview"> }
  | { account: Result<"account.resolve">["account"] };

/**
 * Asks for both at once, the second by the mode the plan had last (ADE-661).
 * When the mode turns out changed, that answer is dropped and the right one is
 * asked for. Undefined once nobody wants the answer any more.
 */
export function createStartReads() {
  let last: { project: string; managed: boolean } | undefined;
  return async (
    reads: Reads,
    input: Args<"account.resolve"> & { project_id: string },
    chosen: Args<"account.resolve">["client"] | undefined,
    wanted: () => boolean,
  ): Promise<StartAnswer | undefined> => {
    const { project_id } = input;
    const preview = () =>
      reads.previewPlan({
        project_id,
        target: "new_agent",
        ...(chosen ? { client: chosen } : {}),
      });
    const known = last?.project === project_id ? last.managed : undefined;
    const plan = fromPlanReader("start-reads", "start selection", () =>
      reads.getPlan(project_id),
    );
    const previewed = known === true ? preview() : undefined;
    const resolved = known === false ? reads.resolve(input) : undefined;
    // Asked for the other mode, a refusal says as little as an answer.
    previewed?.catch(() => undefined);
    resolved?.catch(() => undefined);
    const managed = (await plan).mode === "managed";
    last = { project: project_id, managed };
    if (!wanted()) return;
    if (managed) return { preview: await (previewed ?? preview()) };
    const { account } = await (resolved ?? reads.resolve(input));
    return { account };
  };
}
