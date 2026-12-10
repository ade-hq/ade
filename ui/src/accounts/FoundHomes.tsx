// The homes the core found for a client (accounts.md 2.2): the documented
// places and the scan for folders that hold a sign-in. Each shows its folder
// and where it came from. For a client with a status command, «Проверить вход»
// asks the client who is signed in there; nothing asks before that tap, and the
// answer is never stored.
import { For, Show, createSignal, createUniqueId } from "solid-js";
import { ClientName } from "../clients/ClientMark";
import type { AccountActions } from "../data/projects-source";
import type {
  Common_AccountClient,
  Common_AccountGenerator,
  Common_AccountHomeCandidate,
  Common_AccountSignIn,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { homeShort, pathPieces } from "./homePath";

const text = strings.accounts;

type Who = Common_AccountSignIn | "failed" | "asking" | null;

/** Claude Code and Codex have a status command the core can ask (1.5). */
const probed = (client: Common_AccountClient) =>
  client === "claude_code" || client === "codex";

function whoText(who: Who): string {
  if (who === null) return text.found.notChecked;
  if (who === "asking") return text.found.checking;
  if (who === "failed") return text.found.checkFailed;
  const state = text.signIn[who.state];
  const known = [who.identity, who.plan].filter((part): part is string =>
    Boolean(part),
  );
  return known.length > 0 ? `${state}: ${known.join(", ")}` : state;
}

/**
 * A folder's path on a line of its own, the home as ~ and a line break
 * allowed after each separator; the whole path is the tooltip and is read.
 */
function FoundPath(props: { path: string; home: string | null }) {
  const shown = homeShort(props.path, props.home);
  const pieces = (path: string) =>
    pathPieces(path).map((piece) => [piece, <wbr />]);
  return (
    <span class="candidate-name" translate="no" title={props.path}>
      <Show when={shown !== props.path} fallback={pieces(props.path)}>
        <span aria-hidden="true">{pieces(shown)}</span>
        <span class="visually-hidden">{props.path}</span>
      </Show>
    </span>
  );
}

function FoundHome(props: {
  actions: AccountActions;
  candidate: Common_AccountHomeCandidate;
  home: string | null;
  homeVariable: string | null;
  disabled: boolean;
  onAdd: (
    path: string,
    generator: Common_AccountGenerator | null,
    signedIn: boolean,
  ) => void;
}) {
  const candidate = props.candidate;
  const warning = createUniqueId();
  const [who, setWho] = createSignal<Who>(null);
  /** Codex writes into the folder it checks: said once above the list, and
      on this row as the check's tooltip and description. */
  const warned = () => candidate.client === "codex" && who() === null;
  // Running a client in a folder can write its files there, so nothing asks
  // until the owner taps «Проверить вход» on this row (accounts.md 2.2).
  function check() {
    setWho("asking");
    props.actions
      .probeHome({ client: candidate.client, path: candidate.path })
      .then(
        (result) => setWho(result.sign_in),
        () => setWho("failed"),
      );
  }
  const signedIn = () => {
    const answer = who();
    return typeof answer === "object" && answer?.state === "signed_in";
  };
  return (
    <li class="candidate">
      <span class="candidate-text">
        <FoundPath path={candidate.path} home={props.home} />
        <span class="candidate-meta">
          <span class="muted">
            {candidate.found_by === "client_default"
              ? text.found.client_default
              : candidate.found_by === "scan"
                ? text.found.scan
                : text.found.environment(props.homeVariable ?? "")}
          </span>
          <Show when={probed(candidate.client)}>
            <span class="muted candidate-who" translate="no" role="status">
              {whoText(who())}
            </span>
          </Show>
        </span>
        <Show when={warned()}>
          <span id={warning} class="visually-hidden">
            {text.found.codexWrites}
          </span>
        </Show>
        <Show when={candidate.generator}>
          {(generator) => (
            <span class="accounts-hint">
              {text.found.generator(text.generators[generator().name])}
            </span>
          )}
        </Show>
      </span>
      <span class="candidate-actions">
        <Show when={probed(candidate.client)}>
          <button
            type="button"
            class="quiet"
            aria-label={text.found.checkLabel(candidate.path)}
            aria-describedby={warned() ? warning : undefined}
            title={warned() ? text.found.codexWrites : undefined}
            disabled={who() === "asking"}
            onClick={check}
          >
            {text.found.check}
          </button>
        </Show>
        <button
          type="button"
          aria-label={text.found.addLabel(candidate.path)}
          disabled={props.disabled}
          onClick={() =>
            props.onAdd(candidate.path, candidate.generator, signedIn())
          }
        >
          {text.found.add}
        </button>
      </span>
    </li>
  );
}

export function FoundHomes(props: {
  actions: AccountActions;
  client: Common_AccountClient;
  homes: readonly Common_AccountHomeCandidate[];
  /** The user's home, shown as ~ in the paths; null shows them whole. */
  home: string | null;
  homeVariable: string | null;
  disabled: boolean;
  onAdd: (
    path: string,
    generator: Common_AccountGenerator | null,
    signedIn: boolean,
  ) => void;
}) {
  return (
    <div class="accounts-found">
      <h5>
        <ClientName client={props.client}>
          {text.found.offer(props.homes.length)}
        </ClientName>
      </h5>
      <Show when={props.client === "codex"}>
        <p class="muted">{text.found.codexWritesAll}</p>
      </Show>
      <ul class="candidates">
        <For
          each={props.homes}
          keyed={(home) => `${home.client}\n${home.path}`}
        >
          {(candidate) => (
            <FoundHome
              actions={props.actions}
              candidate={candidate()}
              home={props.home}
              homeVariable={props.homeVariable}
              disabled={props.disabled}
              onAdd={props.onAdd}
            />
          )}
        </For>
      </ul>
      <p class="muted">{text.found.shared}</p>
    </div>
  );
}
