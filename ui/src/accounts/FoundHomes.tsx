// The homes the core found for a client (accounts.md 2.2): the documented
// places and the scan for folders that hold a sign-in. Each shows its folder
// and where it came from. For a client with a status command, «Проверить вход»
// asks the client who is signed in there; nothing asks before that tap, and the
// answer is never stored.
import { For, Show, createSignal } from "solid-js";
import { ClientName } from "../clients/ClientMark";
import type { AccountActions } from "../data/projects-source";
import type {
  Common_AccountClient,
  Common_AccountGenerator,
  Common_AccountHomeCandidate,
  Common_AccountSignIn,
} from "../ipc/wire.generated";
import { strings } from "../strings";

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

function FoundHome(props: {
  actions: AccountActions;
  candidate: Common_AccountHomeCandidate;
  homeVariable: string | null;
  disabled: boolean;
  onAdd: (
    path: string,
    generator: Common_AccountGenerator | null,
    signedIn: boolean,
  ) => void;
}) {
  const candidate = props.candidate;
  const [who, setWho] = createSignal<Who>(null);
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
        <span class="candidate-name" translate="no">
          {candidate.path}
        </span>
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
          <Show when={candidate.client === "codex" && who() === null}>
            <span class="muted">{text.found.codexWrites}</span>
          </Show>
        </Show>
        <Show when={candidate.generator}>
          {(generator) => (
            <span class="accounts-hint">
              {text.found.generator(text.generators[generator().name])}
            </span>
          )}
        </Show>
      </span>
      <Show when={probed(candidate.client)}>
        <button
          type="button"
          class="quiet"
          aria-label={text.found.checkLabel(candidate.path)}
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
    </li>
  );
}

export function FoundHomes(props: {
  actions: AccountActions;
  client: Common_AccountClient;
  homes: readonly Common_AccountHomeCandidate[];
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
      <ul class="candidates">
        <For
          each={props.homes}
          keyed={(home) => `${home.client}\n${home.path}`}
        >
          {(candidate) => (
            <FoundHome
              actions={props.actions}
              candidate={candidate()}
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
