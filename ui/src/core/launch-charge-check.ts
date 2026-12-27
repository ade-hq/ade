import { createEffect, createSignal, onCleanup } from "solid-js";
import { reportedKind } from "../accounts/clients";
import {
  programChecksCharges,
  signedInByToken,
} from "../accounts/extra-charges";
import type { AccountActions } from "../data/projects-source";
import type {
  Common_Account,
  Common_AccountClient,
} from "../ipc/wire.generated";
import type { LaunchPreview } from "./launch-account";

// The core's default reading age and minimum interval (accounts.md 4.2).
const CHARGE_FRESH_MS = 5 * 60_000;
const READ_INTERVAL_MS = 60_000;
const PRESS_WAIT_MS = 5_000;
const requested = new WeakMap<AccountActions, Map<string, number>>();

const canRead = (account: Common_Account) =>
  programChecksCharges(account) &&
  account.kind === "subscription" &&
  account.sign_in.state === "signed_in" &&
  reportedKind(account.sign_in) === "subscription" &&
  !signedInByToken(account) &&
  account.home.state === "ok" &&
  !account.home.changed;

const checkedAt = (account: Common_Account) =>
  Date.parse(account.extra_charges?.last_known?.checked_at ?? "");

/** The existing limits request runs in the background. Only the core can report a new reading. */
export function createEarlyChargeCheck(
  actions: () => AccountActions | null,
  accounts: () => readonly string[] | undefined,
) {
  let previous: AccountActions | null = null;
  const seen = new Set<string>();
  createEffect(
    () => {
      const source = actions();
      return [source, accounts(), source?.list()] as const;
    },
    ([source, ids, listed]) => {
      if (!source || source !== previous || !ids) seen.clear();
      previous = source;
      if (!source || !ids?.length) return;
      let recent = requested.get(source);
      if (!recent) requested.set(source, (recent = new Map()));
      const now = Date.now();
      for (const account of listed ?? []) {
        if (
          !ids.includes(account.id) ||
          seen.has(account.id) ||
          !canRead(account)
        )
          continue;
        if (!(now - checkedAt(account) > CHARGE_FRESH_MS)) continue;
        seen.add(account.id);
        if (now - (recent.get(account.id) ?? 0) < READ_INTERVAL_MS) continue;
        recent.set(account.id, now);
        void source.readLimits(account.id).catch(() => {});
      }
    },
  );
}

const readingReason = (reason: unknown) =>
  reason === "metered" ||
  reason === "limits_unknown" ||
  reason === "vendor_limit_unknown";

export function previewChargeAccounts(preview: LaunchPreview) {
  return [
    ...(preview.choice?.applies ? [preview.choice.account_id] : []),
    ...(preview.next ? [preview.next.account_id] : []),
    ...(preview.skipped ?? [])
      .filter(({ reason }) => readingReason(reason))
      .map(({ account_id }) => account_id),
  ];
}

/** A hint for the button only. The core chooses the account, checks its gates and owns the wait. */
export function pressChargeAccount(
  preview: LaunchPreview | undefined,
  accounts: readonly Common_Account[] | undefined,
  client?: Common_AccountClient,
): Common_Account | undefined {
  if (
    !preview ||
    preview.choice?.applies ||
    preview.reason === "project_paused" ||
    preview.reason === "capacity_block"
  )
    return;
  if (preview.move_charge_check) {
    return accounts?.find(
      (account) =>
        account.id === preview.move_charge_check?.account_id &&
        (!client || account.client === client) &&
        canRead(account) &&
        account.overage === "unknown" &&
        !(Date.now() - checkedAt(account) <= CHARGE_FRESH_MS),
    );
  }
  const now = Date.now();
  if (preview.next) {
    return accounts?.find(
      (account) =>
        account.id === preview.next?.account_id &&
        canRead(account) &&
        account.overage === "unknown" &&
        !(now - checkedAt(account) <= CHARGE_FRESH_MS),
    );
  }
  for (const skip of preview.skipped ?? []) {
    if (!readingReason(skip.reason)) continue;
    const account = accounts?.find(({ id }) => id === skip.account_id);
    if (!account || (client && account.client !== client) || !canRead(account))
      continue;
    const age = now - checkedAt(account);
    if (account.overage === "possible") {
      if (account.extra_charges?.source !== "person" && age > CHARGE_FRESH_MS)
        return account;
    } else if (
      !(now - Date.parse(account.limits?.read_at ?? "") <= CHARGE_FRESH_MS) ||
      (account.overage === "unknown" && !(age <= CHARGE_FRESH_MS)) ||
      age > CHARGE_FRESH_MS
    )
      return account;
  }
}

/** The label is transient, including if the actual launch takes longer after the check. */
export function createChargeProgress(busy: () => boolean) {
  const [checking, setChecking] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const clear = () => {
    clearTimeout(timer);
    setChecking(false);
  };
  createEffect(busy, (working) => {
    if (!working) clear();
  });
  onCleanup(() => clearTimeout(timer));
  return {
    active: () => busy() && checking(),
    begin(needed: boolean) {
      clear();
      if (!needed) return;
      setChecking(true);
      timer = setTimeout(clear, PRESS_WAIT_MS);
    },
  };
}
