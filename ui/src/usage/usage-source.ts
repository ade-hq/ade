// The interface «Лимиты», «Расход» and «Модели» read through, in the rail and
// on the project overview (docs/contracts/usage.md 5.2). The core computes
// every number and state; the views only draw what a result holds.
import { createContext, type Accessor } from "solid-js";
import type { Args, Result } from "../ipc/wire";

export type LimitsResult = Result<"usage.limits">;
export type LimitsAccount = LimitsResult["accounts"][number];
export type SpendArgs = Args<"usage.spend">;
export type SpendFilter = NonNullable<SpendArgs["filter"]>;
export type SpendResult = Result<"usage.spend">;
export type SpendRow = SpendResult["rows"][number];
export type ModelsArgs = Args<"usage.models">;
export type ModelsResult = Result<"usage.models">;
export type ModelRow = ModelsResult["models"][number];
export type Rate = SpendResult["rates"][number];

/** Why a view has nothing to draw. */
export type UsageProblem =
  /** This connection has no access to these operations. */
  | "unsupported"
  /** The running core does not support the app's usage operations. */
  | "older_core"
  | "offline"
  /** The result is above the frame limit; the core never sends a shorter list. */
  | "too_large"
  /** The scope names a project the core does not have. */
  | "not_found"
  | "failed";

export interface UsageWatch<T> {
  /**
   * The last answer to the period, scope and dimension asked now. It stays
   * while the same question is asked again or for more rows; under another
   * one there is no result until its own answer.
   */
  result: Accessor<T | undefined>;
  /** No answer yet, or the one on screen has fewer rows than asked now. */
  pending: Accessor<boolean>;
  problem: Accessor<UsageProblem | null>;
  retry: () => void;
}

export interface LimitsScope {
  projectId: string | null;
  /** Which accounts opening the view reads: all it lists, or the project's. */
  reads: "all" | "project" | "none";
}

export interface LimitsWatch extends UsageWatch<LimitsResult> {
  /** Keep only these drawn accounts current while the screen is visible. */
  showAccounts?: (ids: Accessor<readonly string[]>) => void;
  /** The account is being read and has no last number to show. */
  reading: (accountId: string) => boolean;
  /** The last such call ended in an error. */
  readFailed: (accountId: string) => boolean;
  read: (accountId: string) => void;
}

/**
 * Each watch lives as long as the component that asked for it, and asks
 * nothing while its arguments are null.
 */
export interface UsageSource {
  watchLimits(scope: Accessor<LimitsScope | null>): LimitsWatch;
  watchSpend(args: Accessor<SpendArgs | null>): UsageWatch<SpendResult>;
  watchModels(args: Accessor<ModelsArgs | null>): UsageWatch<ModelsResult>;
}

/** Provided where the app mounts, with the core's source or the demo's. */
export const UsageSourceContext = createContext<UsageSource>();
