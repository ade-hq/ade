// The owner reads the core's and the bridge's errors in Russian: one line by
// the error's code, and the core's own words below it for the details.
import { refusedUnasked } from "../accounts/unmeasured";
import { BridgeEnded, BridgeError } from "../ipc/carriers";
import { CoreBye, CoreError, CoreSilent } from "../ipc/client";
import { CoreNotReady, RestartIncomplete } from "../data/core-source";
import { cutShort, neverSent } from "../data/start-reason";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import {
  chosenClientText,
  heldText,
  overloadedText,
  planRefusalText,
  slowedText,
} from "./holds";

const text = strings.core;

export function sandboxReason(reason: unknown) {
  const words = strings.worktreeSandbox;
  switch (reason) {
    case "sandbox_launcher_pending":
      return words.linux;
    case "sandbox_windows_unavailable":
      return words.windows;
    case "sandbox_macos_unavailable":
      return words.macos;
    case "sandbox_platform_unavailable":
      return words.platform;
    case "sandbox_linked_worktree_required":
      return words.linked;
    case "bubblewrap_missing":
      return words.bubblewrap;
    case "sandbox_setup_failed":
      return words.setupFailed;
    case "sandbox_launch_failed":
      return words.launchFailed;
  }
}

export interface ErrorText {
  /** The Russian line. */
  text: string;
  /** The code and the core's own message, when there is one. */
  detail: string | null;
}

function codexStorageRefusal(
  details: Record<string, unknown>,
): ErrorText | undefined {
  const { what, reason, storage } = details;
  if (
    what !== "codex_sandbox_storage" ||
    typeof storage !== "string" ||
    (reason !== "missing" &&
      reason !== "other_place" &&
      reason !== "not_writable" &&
      reason !== "setting")
  )
    return undefined;
  const words = strings.worktreeSandbox.codexStorage;
  return {
    text: words.title,
    detail: `${words[reason](storage)} ${words.remedy}`,
  };
}

function what(details: Record<string, unknown>): string | null {
  const value = details.what ?? details.reason;
  return typeof value === "string" ? value : null;
}

/** The code that an error's cause goes by, wherever the core puts it. */
function causeCode(details: Record<string, unknown>): string | null {
  const value = what(details) ?? details.platform_code ?? details.state;
  return typeof value === "string" ? value : null;
}

/** An account that cannot start names why, when the core says (accounts.md 6.4). */
function unusableText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  if (code === "account_unusable" && details.reason === "key_route") {
    return typeof details.path === "string" &&
      (details.vendor === "Anthropic" || details.vendor === "OpenAI")
      ? text.unusableKeyRoute(
          details.path,
          details.vendor,
          typeof details.host === "string" ? details.host : undefined,
        )
      : text.unusable.key_route;
  }
  if (code === "account_unusable" && details.reason === "key_sign_in")
    return `${text.unusable.key_sign_in} ${strings.terminal.role.keySignInRepair}`;
  if (code !== "account_unusable" || typeof details.reason !== "string")
    return undefined;
  if (details.reason === "project_threshold_reached") {
    const words = strings.accounts.limitPolicy;
    const { percent, limit_percent } = details;
    return typeof percent === "number" && typeof limit_percent === "number"
      ? words.refusedAt(percent, limit_percent)
      : words.refused;
  }
  const said = text.unusable[details.reason];
  if (details.reason === "vendor_limit_unknown")
    return `${said} ${text.limitAdvice.unknown}`;
  if (details.reason === "vendor_limit_reached") {
    const reset = details.resets_at;
    return `${said} ${text.limitAdvice.reached(typeof reset === "string" ? reset : undefined)}`;
  }
  return said;
}

/** Why OpenCode does not start: most often its model (adapters.md 6.8). */
function openCodeModelText(
  details: Record<string, unknown>,
): string | undefined {
  const model = typeof details.model === "string" ? details.model : "";
  switch (details.what) {
    case "opencode_model_not_chosen":
      return text.openCodeModel.notChosen;
    case "opencode_model_not_found":
      return text.openCodeModel.notFound(model);
    case "opencode_model_not_confirmed":
      return text.openCodeModel.notConfirmed(model);
    case "opencode_content_unreadable":
      return text.openCodeModel.contentUnreadable;
  }
}

/** A saved conversation that is open in a terminal: which one, by its tab's name (adapters.md I4). */
function conversationOpenText(
  details: Record<string, unknown>,
): string | undefined {
  const open = details.terminal;
  if (details.reason !== "lease_held" || typeof open !== "object" || !open)
    return undefined;
  const { client, position } = open as Record<string, unknown>;
  const name = clientName(client);
  return name && typeof position === "number"
    ? text.conversationOpen(strings.terminal.option(name, position))
    : undefined;
}

/** The name of a client that this app knows. */
function clientName(client: unknown): string | undefined {
  return Object.entries(clientNames).find(([key]) => key === client)?.[1];
}

/** Somebody went on with the conversation while a start copied it (past-sessions.md). */
const conversationChanged = (
  code: string,
  details: Record<string, unknown>,
): string | undefined =>
  code === "not_resumable" && details.reason === "changed"
    ? text.conversationChanged
    : undefined;

/** What about the client keeps a session from its resume (adapters.md 4.1, 4.4, 4.5). */
function clientRefusalText(
  details: Record<string, unknown>,
): string | undefined {
  const name = clientName(details.client);
  if (!name) return undefined;
  const words = strings.terminal.role.hookStatus;
  switch (details.reason) {
    case "client_too_old":
      return details.client === "antigravity"
        ? words.tooOldToResume(name)
        : words.tooOldUntilUpdated(name);
    case "hooks_disabled":
      return words.offToResume(name);
  }
}

/** What in the person's settings leads an older Antigravity off the subscription (adapters.md 4.5). */
function antigravityRouteText(
  details: Record<string, unknown>,
): string | undefined {
  const { what, routes, min_version: version } = details;
  if (
    what !== "billing_route" ||
    !Array.isArray(routes) ||
    typeof version !== "string"
  )
    return undefined;
  const provider = routes.includes("model_provider");
  const cloud = routes.includes("google_cloud");
  // A route that this app does not know is named by the core's message only.
  if (Number(provider) + Number(cloud) !== routes.length) return undefined;
  const words = text.antigravityRoute;
  if (provider && cloud) return words.both(version);
  if (provider) return words.provider(version);
  return cloud ? words.cloud(version) : undefined;
}

/** The step needs models of two makers, and the project has those of one (strictness.md 2). */
export const lacksMaker = (
  code: string,
  details: Record<string, unknown>,
): boolean => code === "conflict" && details.reason === "one_maker";

/** What an error's reason code says in words, where the app has them. */
export function reasonText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  if (details.what === "local_role") {
    const local = strings.terminal.single.local;
    switch (details.reason) {
      case "local_platform":
        return local.platform(
          (
            { linux: "Linux", macos: "macOS", windows: "Windows" } as Record<
              string,
              string
            >
          )[String(details.platform)] ?? String(details.platform),
        );
      case "local_client":
        return local.client(String(details.version));
      case "local_server":
        return local.server;
      case "local_key":
        return local.keyError;
      case "local_model":
        return local.missing(String(details.model));
      case "local_tools":
        return local.tools(String(details.model));
      case "local_context":
        return local.tooSmall(
          String(details.model),
          Number(details.tokens),
          Number(details.min),
        );
      case "local_route":
        return local.route(String(details.model));
      case "local_selection":
        return local.selection;
    }
  }
  if (details.reason === "core_replaced") return text.build.replaced;
  if (details.reason === "project_paused") return text.paused.refused;
  if (details.reason === "wait_over") return text.waitOver;
  if (code === "conflict" && details.reason === "unknown_limit_offer_changed")
    return text.launchAccount.limitOfferChanged;
  switch (details.reason) {
    case "codex_hooks_pending":
      return strings.waiting.codexStarts.waiting(
        strings.waiting.codexStarts.task,
      );
    case "codex_hook_proof_pending":
      return strings.waiting.codexStarts.checking;
    case "codex_hook_proof_unavailable":
      return strings.waiting.codexStarts.silent;
    case "codex_hook_payment_changed":
      return strings.waiting.codexStarts.paymentChanged;
    case "codex_hook_start_reorder":
    case "codex_hook_prompt_lost":
      return strings.waiting.codexStarts.reorder;
    case "codex_hook_start_cancelled":
      return strings.waiting.codexStarts.cancelled;
  }
  if (code === "invalid_argument" && details.reason === "account_plan_empty")
    return strings.accounts.plan.emptySave;
  if (lacksMaker(code, details)) return text.oneMaker.refused;
  return (
    sandboxReason(details.platform_code ?? details.what) ??
    heldText(code, details) ??
    overloadedText(code, details) ??
    slowedText(code, details) ??
    chosenClientText(code, details) ??
    planRefusalText(code, details) ??
    refusedUnasked(code, details) ??
    (code === "no_account" && details.reason === "no_default"
      ? text.noDefaultAccount
      : undefined) ??
    unusableText(code, details) ??
    openCodeModelText(details) ??
    conversationOpenText(details) ??
    conversationChanged(code, details) ??
    clientRefusalText(details) ??
    antigravityRouteText(details) ??
    (details.what === "permission_profile_blocked"
      ? strings.rolePermission.blocked
      : details.what === "permission_profile_launcher"
        ? strings.rolePermission.launcher
        : details.what === "permission_resume_unread"
          ? strings.rolePermission.resumeUnread
          : undefined)
  );
}

/** Reasons that stand for several causes: only the core's message tells which one it was. */
const severalCauses = new Set([
  "sandbox_setup_failed",
  "sandbox_launch_failed",
  "sandbox_linked_worktree_required",
]);

/**
 * The codes under a line, with the core's own message between them unless the line has `said` the
 * cause in the app's words (ADE-660). A cause whose message holds more than the words, a path or a
 * number, belongs in `severalCauses` until the words name it.
 */
export function coreDetail(
  code: string,
  message: string | null | undefined,
  reason: string | null | undefined,
  said: boolean,
): string {
  const enough = said && !severalCauses.has(reason ?? "");
  return [text.errorCode(code), enough ? null : message, reason]
    .filter(Boolean)
    .join(" · ");
}

/** An answer to an agent whose stop did not end in time: the agent has not got it. */
export const isStillStopping = (
  code: string,
  details: Record<string, unknown>,
): boolean => code === "timeout" && details.what === "stop";

/** A screen's own line for a code, before the general ones. */
export type ErrorTexts = (
  code: string,
  details: Record<string, unknown>,
) => string | undefined;

/**
 * The words of a held Codex start's own row for its blocker (ADE-1230). They say that the start
 * waits, so a refused first Start never gets them.
 */
export const heldStartText: ErrorTexts = (_code, details) =>
  details.reason === "invalid_pick_policy"
    ? strings.waiting.codexStarts.policyUnread
    : undefined;

export function describeError(
  error: unknown,
  plain = false,
  texts?: ErrorTexts,
): ErrorText {
  const details: Record<string, unknown> =
    error instanceof CoreError ? error.payload.details : {};
  const storage = codexStorageRefusal(details);
  if (storage) return storage;
  const own = (code: string, of: Record<string, unknown>) =>
    texts?.(code, of) ??
    reasonText(code, of) ??
    // A core that has not opened its store says `locked` too, and there a press does not help.
    (code === "store_unavailable" &&
    of.state === "locked" &&
    error instanceof CoreError &&
    error.payload.retryable &&
    !error.payload.admitted
      ? text.storeHeld
      : undefined) ??
    (isStillStopping(code, of) ? text.answerUnheard : undefined) ??
    (code === "unsupported" &&
    of.what === "managed_dialogue" &&
    of.reason === undefined
      ? strings.terminal.dialogue.composer.otherClient
      : undefined);
  const byCode = (code: string) =>
    own(code, details) ??
    text.errors[code] ??
    (plain ? text.unexpected : text.unknownError(code));

  // The core said nothing, so there are no words of its own to add.
  if (error instanceof CoreSilent)
    return {
      text: text.noCore.desktop.no_answer[0] ?? text.unexpected,
      detail: null,
    };
  if (cutShort(error)) return { text: byCode("request_cut"), detail: null };
  if (neverSent(error)) return { text: byCode("not_connected"), detail: null };
  if (plain) {
    const code =
      typeof error === "object" && error !== null && "code" in error
        ? error.code
        : null;
    return {
      text: typeof code === "string" ? byCode(code) : text.unexpected,
      detail: null,
    };
  }
  if (error instanceof CoreError) {
    const details = error.payload.details;
    const paths = details.paths;
    const sandboxPaths =
      details.reason === "sandbox_identity" &&
      Array.isArray(paths) &&
      paths.length > 0 &&
      paths.every((path: unknown) => typeof path === "string")
        ? paths.join(", ")
        : null;
    // Words that stand without the details too are for the code alone, not for the cause.
    const words = own(error.code, details);
    const said =
      sandboxPaths !== null ||
      (words !== undefined && words !== own(error.code, {}));
    return {
      text: sandboxPaths
        ? text.sandbox.inspectPaths(sandboxPaths)
        : byCode(error.code),
      detail: coreDetail(error.code, error.message, causeCode(details), said),
    };
  }
  if (error instanceof BridgeError)
    return { text: byCode(error.code), detail: error.detail || null };
  if (error instanceof BridgeEnded)
    return {
      text: byCode("connection_closed"),
      detail: error.detail ?? error.reason,
    };
  if (error instanceof CoreBye)
    return {
      text: byCode("connection_closed"),
      detail: `${error.frame.code}: ${error.frame.message}`,
    };
  if (error instanceof RestartIncomplete)
    return {
      text: text.build.incomplete(error.reason, error.build),
      detail: null,
    };
  if (error instanceof CoreNotReady)
    return {
      text: byCode(
        error.state === "degraded" ? "store_unavailable" : "not_ready",
      ),
      detail: error.message,
    };
  if (error instanceof Error)
    return { text: text.unexpected, detail: error.message };
  if (typeof error === "object" && error !== null && "code" in error) {
    const { code, detail } = error as { code: unknown; detail?: unknown };
    if (typeof code === "string")
      return {
        text: byCode(code),
        detail: typeof detail === "string" ? detail : null,
      };
  }
  return { text: text.unexpected, detail: String(error) };
}
