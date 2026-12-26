// The homes the core found for a client (accounts.md 2.2): the documented
// places and the scan for folders that hold a sign-in, folded under
// «Найдено: N» until opened. A folder is one line: its path cut in the
// middle (the whole path is the tooltip and is read), or who is signed in
// there once known. Where it was found is the row's description. For a
// client with a status command, «Проверить вход» asks the client who is
// signed in there; nothing asks before that tap, and the answer is never
// stored. In the wizard «Добавить» takes a folder at once, so it asks first.
import {
  For,
  Show,
  createSignal,
  createUniqueId,
  onCleanup,
  untrack,
} from "solid-js";
import type { AccountActions } from "../data/projects-source";
import type {
  Common_AccountClient,
  Common_AccountGenerator,
  Common_AccountHomeCandidate,
  Common_AccountSignIn,
} from "../ipc/wire.generated";
import { ChevronRight } from "../shell/icons";
import { strings } from "../strings";
import { homeShort, pathEnds } from "./homePath";

const text = strings.accounts;

type Who = Common_AccountSignIn | "failed" | "asking" | null;

/** Claude Code and Codex have a status command the core can ask (1.5). */
const probed = (client: Common_AccountClient) =>
  client === "claude_code" || client === "codex";

function whoText(who: Who, program: string): string {
  if (who === null) return text.found.notChecked;
  if (who === "asking") return text.found.checking;
  if (who === "failed") return text.found.checkFailed(program);
  const state = text.signIn[who.state];
  const known = [who.identity, who.plan].filter((part): part is string =>
    Boolean(part),
  );
  return known.length > 0 ? `${state}: ${known.join(", ")}` : state;
}

/** The short state for the row's chip; nothing before a check. */
function whoChip(who: Who): string {
  if (who === null) return "";
  if (who === "asking") return text.found.asking;
  if (who === "failed") return text.found.noAnswer;
  return text.signIn[who.state];
}

/** Who is signed in, once the client said: the row's main label. */
function whoName(who: Who): string | null {
  if (who === null || typeof who === "string") return null;
  const known = [who.identity, who.plan].filter((part): part is string =>
    Boolean(part),
  );
  return known.length > 0 ? known.join(", ") : null;
}

/**
 * A path on one line, the home as ~ and the cut in the middle, so the
 * folder's own name stays; the whole path is the tooltip and is read.
 */
function FoundPath(props: { path: string; home: string | null }) {
  const ends = () => pathEnds(homeShort(props.path, props.home));
  return (
    <span class="candidate-name mid-path" translate="no" title={props.path}>
      <span class="mid-path-head" aria-hidden="true">
        {ends()[0]}
      </span>
      <span class="mid-path-tail" aria-hidden="true">
        {ends()[1]}
      </span>
      <span class="visually-hidden">{props.path}</span>
    </span>
  );
}

/** With what the client said of the sign-in there; null without an answer. */
type OnAdd = (
  path: string,
  generator: Common_AccountGenerator | null,
  signIn: Common_AccountSignIn | null,
) => void;

function FoundHome(props: {
  actions: AccountActions;
  candidate: Common_AccountHomeCandidate;
  home: string | null;
  homeVariables: readonly string[];
  disabled: boolean;
  /** The line that says what a check writes into the folder. */
  warning: string | undefined;
  /** «Добавить» asks the client first, unless the row has its answer. */
  asks: boolean;
  forms: () => number;
  onAdd: OnAdd;
}) {
  const candidate = props.candidate;
  const described = createUniqueId();
  const [who, setWho] = createSignal<Who>(null);
  const foundBy = () =>
    candidate.found_by === "client_default"
      ? text.found.client_default(text.clients[candidate.client])
      : candidate.found_by === "scan"
        ? text.found.scan
        : text.found.environment(props.homeVariables.join(", "));
  const description = () =>
    [
      foundBy(),
      probed(candidate.client) && who() === null && text.found.notChecked,
    ]
      .filter((part): part is string => Boolean(part))
      .join(". ");
  // Running a client in a folder can write its files there, so nothing asks
  // until the owner taps «Проверить вход» on this row (accounts.md 2.2), or
  // takes the folder: its registration runs the same check.
  function check(): Promise<Common_AccountSignIn | null> {
    setWho("asking");
    return props.actions
      .probeHome({ client: candidate.client, path: candidate.path })
      .then(
        ({ sign_in }) => {
          setWho(sign_in);
          return sign_in;
        },
        () => {
          setWho("failed");
          return null;
        },
      );
  }
  let gone = false;
  onCleanup(() => (gone = true));
  async function add() {
    const row = who();
    const known = typeof row === "string" ? null : row;
    // The core answers a check that ran out of time with `unknown`. The client
    // can have an answer by now, and it decides how the folder is paid.
    const ask =
      props.asks &&
      probed(candidate.client) &&
      (known === null || known.state === "unknown");
    const forms = props.forms();
    const answer = ask ? await check() : known;
    // The part was closed or a form opened while the client was asked: the
    // person has moved on, and the answer only stands on the row.
    if (gone || props.forms() !== forms) return;
    props.onAdd(candidate.path, candidate.generator, answer);
  }
  return (
    <li class="candidate" title={`${candidate.path}\n${description()}`}>
      <span
        class="candidate-text"
        data-signed={whoName(who()) ? "" : undefined}
      >
        <Show
          when={whoName(who())}
          fallback={<FoundPath path={candidate.path} home={props.home} />}
        >
          {(name) => (
            <>
              <span class="candidate-identity" translate="no">
                {name()}
              </span>
              <FoundPath path={candidate.path} home={props.home} />
            </>
          )}
        </Show>
        <span
          class="candidate-who"
          role="status"
          translate="no"
          title={whoText(who(), text.clients[candidate.client])}
          data-state={typeof who() === "object" ? undefined : String(who())}
        >
          {whoChip(who())}
        </span>
        <Show when={candidate.generator}>
          {(generator) => (
            <span class="accounts-hint candidate-generator">
              {text.found.generator(text.generators[generator().name])}
            </span>
          )}
        </Show>
      </span>
      <span id={described} hidden>
        {description()}
      </span>
      <span class="candidate-actions">
        <Show when={probed(candidate.client)}>
          <button
            type="button"
            class="quiet"
            aria-label={text.found.checkLabel(candidate.path)}
            aria-describedby={props.warning}
            disabled={who() === "asking"}
            onClick={check}
          >
            {text.found.check}
          </button>
        </Show>
        <button
          type="button"
          aria-label={text.found.addLabel(candidate.path)}
          aria-describedby={described}
          disabled={props.disabled || (props.asks && who() === "asking")}
          onClick={() => void add()}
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
  homeVariables: readonly string[];
  disabled: boolean;
  /** In the wizard: unfolded from the start, and «Добавить» asks first. */
  inPlace?: boolean;
  /** How many forms were opened beside the list so far. */
  forms: () => number;
  onAdd: OnAdd;
}) {
  const list = createUniqueId();
  const warning = createUniqueId();
  /** Codex writes into the folder it checks: said before any check, once. */
  const warned = () => props.client === "codex";
  const [open, setOpen] = createSignal(untrack(() => props.inPlace === true));
  return (
    <div class="accounts-found">
      <button
        type="button"
        class="quiet accounts-found-toggle"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={list}
        onClick={() => setOpen(!open())}
      >
        <ChevronRight />
        {text.found.toggle(props.homes.length)}
      </button>
      <Show when={open() && warned()}>
        <p id={warning} class="accounts-found-note">
          {text.found.codexWritesAll}
        </p>
      </Show>
      <ul id={list} class="candidates" hidden={!open()}>
        <For
          each={props.homes}
          keyed={(home) => `${home.client}\n${home.path}`}
        >
          {(candidate) => (
            <FoundHome
              actions={props.actions}
              candidate={candidate()}
              home={props.home}
              homeVariables={props.homeVariables}
              disabled={props.disabled}
              warning={warned() ? warning : undefined}
              asks={props.inPlace === true}
              forms={props.forms}
              onAdd={props.onAdd}
            />
          )}
        </For>
      </ul>
    </div>
  );
}
