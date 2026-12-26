import type { Result } from "../ipc/wire";

type Preparation = Result<"project.branch.prepare">;
type Refusal = Extract<Preparation, { reason: string }>["reason"];

export async function finishBranchPick(
  prepare: () => Promise<Preparation>,
  accept: (ref: string) => void | Promise<void>,
  refuse: (reason: Refusal) => void,
) {
  let result: Preparation;
  try {
    result = await prepare();
  } catch {
    refuse("failed");
    return;
  }
  if ("ref" in result) await accept(result.ref);
  else refuse(result.reason);
}
