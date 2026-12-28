import { CoreError, type CoreClient } from "../ipc/client";
import type {
  Common_Account,
  Common_PaymentTerms,
  Common_PaymentTermsChanged,
} from "../ipc/wire.generated";
import { strings } from "../strings";

const feature = "payment_terms";
const text = strings.core.launchAccount;

type PaymentConnection = {
  welcome: Pick<CoreClient["welcome"], "features">;
};

export function supportsPaymentTerms(
  client: PaymentConnection | undefined,
): boolean {
  return Boolean(client?.welcome.features.includes(feature));
}

export function shownPayment(
  client: PaymentConnection | undefined,
  account: Common_Account | undefined,
  costShown: boolean,
) {
  if (
    !supportsPaymentTerms(client) ||
    (account && !hasPaymentTerms(account.client))
  )
    return {};
  const terms = paymentSnapshot(account);
  if (!costShown && paymentCost(terms, account?.label ?? "")) return {};
  return { payment_terms: terms };
}

export function hasPaymentTerms(client: Common_Account["client"]): boolean {
  return (
    client === "antigravity" || client === "claude_code" || client === "codex"
  );
}

export function paymentSnapshot(
  account: Common_Account | undefined,
): Common_PaymentTerms {
  return (
    account?.payment_terms ?? {
      account_id: account?.id,
      payer: "unverified",
      extra_charges: "unreadable",
    }
  );
}

export function paymentWarning(
  client: CoreClient | undefined,
  account: Common_Account | undefined,
): string | undefined {
  const snapshot = shownPayment(client, account, true).payment_terms;
  if (snapshot) return paymentCost(snapshot, account?.label ?? "");
  if (account?.antigravity_google_cloud)
    return strings.core.antigravityRoute.warning;
}

export function paymentCost(
  payment: Common_PaymentTerms,
  accountLabel: string,
): string | undefined {
  const cloud =
    payment.google_cloud === "on"
      ? strings.core.antigravityRoute.warning
      : payment.google_cloud === "unreadable"
        ? text.payment.cloudUnreadable
        : undefined;
  const payer =
    payment.payer === "key"
      ? text.paidStart
      : payment.payer === "unverified"
        ? text.maybePaidStart
        : undefined;
  const extra =
    payment.extra_charges === "possible"
      ? text.overagePossible(accountLabel)
      : payment.extra_charges === "unchecked"
        ? text.overageUnknown(accountLabel)
        : payment.extra_charges === "unreadable"
          ? text.payment.chargesUnreadable
          : undefined;
  return [cloud, payer, extra].filter(Boolean).join(" ") || undefined;
}

export function changedPayment(
  negotiated: boolean,
  error: unknown,
): Common_PaymentTermsChanged | undefined {
  if (!negotiated || !(error instanceof CoreError) || error.payload.admitted)
    return;
  const { reason, account_label, payment_terms, changed } =
    error.payload.details;
  if (
    reason !== "payment_terms_changed" ||
    typeof account_label !== "string" ||
    !payment_terms ||
    typeof payment_terms !== "object" ||
    !Array.isArray(changed)
  )
    return;
  const { account_id, payer, extra_charges, google_cloud } = payment_terms as {
    [field: string]: unknown;
  };
  if (
    typeof account_id !== "string" ||
    (payer !== "subscription" && payer !== "key" && payer !== "unverified") ||
    (extra_charges !== "none" &&
      extra_charges !== "possible" &&
      extra_charges !== "unchecked" &&
      extra_charges !== "unreadable") ||
    (google_cloud !== undefined &&
      google_cloud !== "on" &&
      google_cloud !== "off" &&
      google_cloud !== "unreadable")
  )
    return;
  const fields = (
    ["account", "payer", "extra_charges", "google_cloud"] as const
  ).filter((field) => changed.includes(field));
  if (!fields.length || fields.length !== changed.length) return;
  return {
    reason,
    account_label,
    payment_terms: { account_id, payer, extra_charges, google_cloud },
    changed: fields,
  };
}
