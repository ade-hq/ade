import type { Common_UsageNoneWhy } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { LimitsAccount } from "./usage-source";

export function visibleLimitReason(why: Common_UsageNoneWhy) {
  const text = strings.usage.limits;
  return text.renewalWhy[why] ?? text.why[why];
}

export function limitRenewalLine(account: LimitsAccount | undefined) {
  const renewal = account?.renewal;
  const text = strings.usage.limits;
  switch (renewal?.state) {
    case "working":
      return text.renewalWorking;
    case "failed":
      return `${text.renewalFailed(renewal.since)}. ${visibleLimitReason(renewal.why)}`;
    default:
      return null;
  }
}
