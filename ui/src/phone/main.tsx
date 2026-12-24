import { render } from "@solidjs/web";
import { createSignal } from "solid-js";
import { guessDeviceName, refusesToken } from "../data/lan";
import { CoreBye, CoreError, mark } from "../ipc/client";
import { irohCarrier, type RemoteCore } from "../ipc/iroh";
import { applyTheme } from "../shell/themes";
import { strings } from "../strings";
import { PhonePairingPage, type PhonePhase } from "./PairingPage";
import { loadPhoneApp, PhoneBuildError } from "./loader";
import {
  pairPhone,
  parseLink,
  PhoneStorageError,
  readCore,
  readKey,
  remoteSession,
  saveCore,
  takeFragment,
  type PairingLink,
} from "./pairing";
import "../styles.css";

function bootstrap() {
  mark("page runs");
  const fragment = takeFragment();
  const root = document.getElementById("app");
  if (!root) throw new Error("Missing application root");

  applyTheme();
  start(root, fragment);
}

function start(root: HTMLElement, fragment: ReturnType<typeof takeFragment>) {
  const [phase, setPhase] = createSignal<PhonePhase>("prompt");
  const [error, setError] = createSignal<string | null>(null);
  const [known, setKnown] = createSignal(readCore()?.core ?? null);
  let unmount: (() => void) | undefined;
  let resumeApp: (() => void) | undefined;
  let suspendApp: (() => void) | undefined;
  let busy = false;

  function teardown() {
    resumeApp = undefined;
    suspendApp = undefined;
    unmount?.();
    unmount = undefined;
  }

  function showPairing() {
    teardown();
    document.documentElement.lang = strings.locale.split("-")[0] ?? "en";
    document.title = strings.documentTitle(strings.phonePairing.title);
    unmount = render(
      () => (
        <PhonePairingPage
          phase={phase()}
          error={error()}
          knownCore={known() !== null}
          link={(value) => accept(parseLink(value))}
          pairCode={(code) => {
            const core = known();
            if (core) void attempt(core, { code });
          }}
          retry={() => {
            if (phase() === "mismatch") location.reload();
            else retry();
          }}
        />
      ),
      root,
    );
  }

  function revoked(core: RemoteCore) {
    setKnown(core);
    let message = strings.lan.pairing.revoked;
    try {
      saveCore(core, false);
    } catch {
      message = strings.phonePairing.storage;
    }
    showPairing();
    setPhase("prompt");
    setError(message);
  }

  async function openApp(core: RemoteCore, key: Uint8Array) {
    const carrier = irohCarrier(core, key);
    const client = await remoteSession(carrier);
    let failure: Error | undefined;
    const stopWatching = client.onClose((problem) => {
      failure = problem;
    });
    let removeStyle: (() => void) | undefined;
    try {
      const version = await loadPhoneApp(client.welcome.core.build);
      removeStyle = version.removeStyle;
      if (failure) throw failure;
      unmount?.();
      const app = version.mount(root, {
        carrier,
        welcome: client.welcome,
        core,
        key,
        revoked: () => revoked(core),
      });
      resumeApp = app.resume;
      suspendApp = app.suspend;
      unmount = () => {
        app.dispose();
        version.removeStyle();
      };
    } catch (problem) {
      client.close();
      removeStyle?.();
      throw problem;
    } finally {
      stopWatching();
    }
  }

  async function attempt(
    core: RemoteCore,
    proof?: { secret: string } | { code: string },
  ) {
    if (busy || !isSecureContext) return;
    busy = true;
    let paired = !proof;
    setError(null);
    setPhase("connecting");
    try {
      const key = proof
        ? await pairPhone(core, {
            ...proof,
            name: guessDeviceName(
              navigator.userAgent,
              strings.lan.pairing.names,
            ),
          })
        : readKey();
      if (!key) {
        setPhase("prompt");
        return;
      }
      paired = true;
      setKnown(core);
      await openApp(core, key);
    } catch (problem) {
      const remote = strings.phonePairing;
      const lan = strings.lan.pairing;
      if (problem instanceof PhoneStorageError) {
        setPhase("prompt");
        setError(remote.storage);
      } else if (
        problem instanceof CoreError &&
        problem.code === "pairing_code_invalid"
      ) {
        setPhase("prompt");
        const reason = problem.payload.details.reason;
        const left = problem.payload.details.attempts_left;
        setError(
          proof && "secret" in proof
            ? remote.invalidSecret
            : reason === "expired"
              ? lan.expired
              : reason === "wrong" && typeof left === "number"
                ? lan.wrong(left)
                : lan.none,
        );
      } else if (refusesToken(problem) && paired) {
        revoked(core);
      } else if (
        problem instanceof PhoneBuildError ||
        (problem instanceof CoreBye &&
          problem.frame.code === "unsupported_version")
      ) {
        setPhase("mismatch");
        setError(remote.incompatible);
      } else {
        setPhase(paired ? "offline" : "prompt");
        setError(lan.unreachable);
      }
    } finally {
      busy = false;
    }
  }

  function accept(link: PairingLink | null) {
    if (!isSecureContext || busy) return;
    if (!link) {
      if (!resumeApp) setError(strings.phonePairing.invalidLink);
      return;
    }

    if (resumeApp) showPairing();
    setKnown(link.core);
    setPhase("prompt");
    setError(null);
    if (link.secret !== null) {
      void attempt(link.core, { secret: link.secret });
    } else {
      const saved = readCore();
      if (
        saved?.paired &&
        saved.core.endpoint === link.core.endpoint &&
        saved.core.relay === link.core.relay
      ) {
        void attempt(link.core);
        return;
      }
      try {
        saveCore(link.core, false);
      } catch {
        setError(strings.phonePairing.storage);
      }
    }
  }

  function retry() {
    const saved = readCore();
    if (saved?.paired) void attempt(saved.core);
  }

  showPairing();
  if (!isSecureContext) {
    setPhase("insecure");
    setError(strings.phonePairing.insecure);
    return;
  }
  if (fragment) accept(fragment.link);
  else retry();
  fragment = null;

  window.addEventListener("hashchange", () => {
    const next = takeFragment();
    if (next) accept(next.link);
  });
  // Leaving the page closes the connection at once. Otherwise the core takes
  // the closed browser for a live phone until its transport times out, and the
  // desktop keeps the phone's terminal size meanwhile (core-ipc 4.5.6).
  window.addEventListener("pagehide", () => suspendApp?.());
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) resumeApp?.();
  });
  let hidden = document.visibilityState === "hidden";
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") {
      hidden = true;
      return;
    }
    if (!hidden) return;
    hidden = false;
    if (resumeApp) resumeApp();
    else if (phase() === "offline") retry();
  });
}

bootstrap();
