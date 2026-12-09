import { render } from "@solidjs/web";
import { createSignal } from "solid-js";
import { guessDeviceName, refusesToken } from "../data/lan";
import { CoreBye, CoreClient, CoreError } from "../ipc/client";
import type { RemoteCore } from "../ipc/iroh";
import { applyTheme } from "../shell/themes";
import { strings } from "../strings";
import { PhonePairingPage, type PhonePhase } from "./PairingPage";
import { buildPath, loadPhoneApp, PhoneBuildError } from "./loader";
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

const fragment = takeFragment();
const root = document.getElementById("app");
if (!root) throw new Error("Missing application root");

applyTheme();
start(root, fragment);

function start(root: HTMLElement, fragment: ReturnType<typeof takeFragment>) {
  const [phase, setPhase] = createSignal<PhonePhase>("prompt");
  const [error, setError] = createSignal<string | null>(null);
  const [known, setKnown] = createSignal(readCore()?.core ?? null);
  let unmount: (() => void) | undefined;
  let resumeApp: (() => void) | undefined;
  let active: CoreClient | undefined;
  let generation = 0;
  let busy = false;

  function teardown() {
    generation++;
    resumeApp = undefined;
    unmount?.();
    unmount = undefined;
    active?.close();
    active = undefined;
  }

  function showPairing() {
    teardown();
    document.documentElement.lang = strings.locale.split("-")[0] ?? "en";
    document.title = strings.documentTitle(strings.remote.title);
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
      message = strings.remote.storage;
    }
    showPairing();
    setPhase("prompt");
    setError(message);
  }

  async function connect(core: RemoteCore, key: Uint8Array, expected?: string) {
    const opening = generation;
    try {
      const client = await remoteSession(core, key);
      if (opening !== generation) {
        client.close();
        throw new Error("ADE connection replaced");
      }
      if (expected) {
        try {
          if (buildPath(client.welcome.core.build) !== expected)
            throw new PhoneBuildError();
        } catch (problem) {
          client.close();
          location.reload();
          throw problem;
        }
      }
      active = client;
      client.onClose((problem) => {
        if (refusesToken(problem))
          queueMicrotask(() => {
            if (active === client && resumeApp) revoked(core);
          });
      });
      return client;
    } catch (problem) {
      if (refusesToken(problem) && opening === generation && resumeApp)
        revoked(core);
      throw problem;
    }
  }

  async function openApp(core: RemoteCore, key: Uint8Array) {
    const client = await connect(core, key);
    let removeStyle: (() => void) | undefined;
    try {
      const build = client.welcome.core.build;
      const path = buildPath(build);
      const version = await loadPhoneApp(build);
      removeStyle = version.removeStyle;
      unmount?.();
      let initial: CoreClient | undefined = client;
      const app = version.mount(root, async () => {
        if (!initial) return connect(core, key, path);
        const opened = initial;
        initial = undefined;
        return opened;
      });
      resumeApp = app.resume;
      unmount = () => {
        app.dispose();
        version.removeStyle();
      };
    } catch (problem) {
      client.close();
      removeStyle?.();
      throw problem;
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
      const remote = strings.remote;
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
      if (!resumeApp) setError(strings.remote.invalidLink);
      return;
    }

    if (resumeApp) showPairing();
    setKnown(link.core);
    setPhase("prompt");
    setError(null);
    if (link.secret !== null) {
      void attempt(link.core, { secret: link.secret });
    } else {
      try {
        saveCore(link.core, false);
      } catch {
        setError(strings.remote.storage);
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
    setError(strings.remote.insecure);
    return;
  }
  if (fragment) accept(fragment.link);
  else retry();

  window.addEventListener("hashchange", () => {
    const next = takeFragment();
    if (next) accept(next.link);
  });
  let hidden = document.visibilityState === "hidden";
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") {
      hidden = true;
      return;
    }
    if (!hidden) return;
    hidden = false;
    if (resumeApp) {
      active?.close();
      resumeApp();
    } else if (phase() === "offline") {
      retry();
    }
  });
}
