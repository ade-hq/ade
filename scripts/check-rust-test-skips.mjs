// Inspect Rust test source for a platform condition that quietly exits a test or fixture.
const platform =
  /\b(?:host_os|HostOs|consts :: (?:OS|FAMILY)|Qualification|target_os|target_family)\b|\bcfg ! \( (?:not \( )?(?:windows|unix)\b/;
const capability =
  /\b(?:has_a_probe|never_asked|can_kill_recovery_survivors|programs_are_told|launch_available|orchard_hosted_linux|posix|has_atomic_exchange|empty_netns|probes_profiles|serve_as_other_user|connect_as_other_user|command_with_umask_022|qualified_native|npm_platform|linux_platform|in_delegated_scope|native_hook_endpoint)\b/;
const fixture =
  /\b(?:PlanCore :: start\w*|SocketGit :: (?:new|with_trace_sinks)|RealCore :: start|Dialogue :: install|where_programs_are_told|dialogue_package|dialogue_core|down_at_its_limit)\b/;
const checkedFixture =
  /\b(?:SocketGit|RealCore|PlanCore) :: |\b(?:in_delegated_scope|posix|require_probe|where_programs_are_told|linux_platform|dialogue_core|dialogue_package|down_at_its_limit|orchard_hosted_linux)\b|\bDialogue :: install/;

// Keeping offsets lets the check report the guard, even across comments and multiline branches.
function rustTokens(source) {
  const lexer =
    /\/\*|\/\/[^\r\n]*|[bc]?r(#{0,255})"[\s\S]*?"\1|[bc]?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:u\{[^}]*\}|x\w{2}|[\s\S])|[^'\\\r\n])'|\w+|::|->|[^\s]/g;
  const tokens = [];
  const stack = [];
  for (let match; (match = lexer.exec(source));) {
    const [text] = match;
    if (text === "/*") {
      const delimiters = /\/\*|\*\//g;
      delimiters.lastIndex = lexer.lastIndex;
      let depth = 1;
      for (let next; depth && (next = delimiters.exec(source));)
        depth += next[0] === "/*" ? 1 : -1;
      lexer.lastIndex = depth ? source.length : delimiters.lastIndex;
      continue;
    }
    if (text.startsWith("//")) continue;
    const token = { text, offset: match.index, mate: -1 };
    const at = tokens.length;
    if (text === "(" || text === "{" || text === "[") stack.push(at);
    if (text === ")" || text === "}" || text === "]") {
      const open = stack.pop();
      if (open !== undefined) {
        token.mate = open;
        tokens[open].mate = at;
      }
    }
    tokens.push(token);
  }
  return tokens;
}

const words = (tokens, start, end) =>
  tokens
    .slice(start, end)
    .map(({ text }) => text)
    .join(" ");

function nextBlock(tokens, start) {
  for (let at = start; at < tokens.length; at++) {
    const { text, mate } = tokens[at];
    if (text === "{" || text === "}" || text === ";") return at;
    if ((text === "(" || text === "[") && mate > at) at = mate;
  }
  return tokens.length;
}

function testAttribute(tokens, at) {
  let before = at - 1;
  if (tokens[before]?.text === "async") before--;
  while (tokens[before]?.text === "]") {
    const start = tokens[before].mate;
    if (start < 1 || tokens[start - 1].text !== "#") break;
    if (/^(?:\w+ :: )*test(?: |$)/.test(words(tokens, start + 1, before)))
      return true;
    before = start - 2;
  }
  return false;
}

const linesFor = (source, offset) => source.slice(0, offset).split("\n").length;
const namesIn = (value) => new Set(value.match(/\b\w+\b/g));
const hasName = (condition, needles) =>
  [...namesIn(condition)].some((name) => needles.has(name));
const calls = (condition, names) =>
  [...condition.matchAll(/\b(\w+) \(/g)].some(([, name]) => names.has(name));

function statements(tokens, start, end) {
  let at = start;
  const result = [];
  for (let cursor = start; cursor < end; cursor++) {
    const { text, mate } = tokens[cursor];
    if ((text === "(" || text === "{" || text === "[") && mate > cursor)
      cursor = mate;
    if (text === ";") {
      result.push(words(tokens, at, cursor));
      at = cursor + 1;
    }
  }
  if (at < end) result.push(words(tokens, at, end));
  return result;
}

function findFunctions(tokens) {
  const functions = [];
  for (let at = 0; at < tokens.length - 2; at++) {
    const name = tokens[at + 1].text;
    if (tokens[at].text !== "fn" || !/^\w+$/.test(name)) continue;
    const body = nextBlock(tokens, at + 2);
    if (tokens[body]?.text !== "{" || tokens[body].mate <= body) continue;
    functions.push({
      name,
      signature: words(tokens, at + 2, body),
      body,
      end: tokens[body].mate,
      test: testAttribute(tokens, at),
    });
  }
  return functions;
}

const silentExit = /^return(?: (?:None|false|Ok \( \( \) \)))?$/;
const recorder = /^(?:(?:\w+ :: )*)left_out \( ".+" (?:, )?\)$/;
const testSource = /\/tests\/|(?:\/|_)tests\.rs$/;

function startsStatement(tokens, start, at) {
  for (let i = start; i < at; i++) {
    const { text, mate } = tokens[i];
    if (mate > i) {
      if (mate >= at) return false;
      i = mate;
    } else if (text === ";") start = i + 1;
  }
  return start === at;
}

function afterConditional(tokens, block) {
  let after = tokens[block].mate + 1;
  while (tokens[after]?.text === "else") {
    const next = after + 1;
    if (tokens[next]?.text === "{")
      return { after: tokens[next].mate + 1, fallback: next };
    if (tokens[next]?.text !== "if") break;
    const branch = nextBlock(tokens, next + 1);
    if (tokens[branch]?.text !== "{" || tokens[branch].mate <= branch) break;
    after = tokens[branch].mate + 1;
  }
  return { after, fallback: -1 };
}

export function rustTestSkips(file, source) {
  const tokens = rustTokens(source);
  const functions = findFunctions(tokens);
  // Same-file boolean and optional predicates can hide the host decision from an if or let-else.
  const predicates = new Set(
    functions
      .filter(
        ({ test, signature, body, end }) =>
          !test &&
          /-> (?:bool|Option)\b/.test(signature) &&
          platform.test(words(tokens, body + 1, end)) &&
          !/\bleft_out \(/.test(words(tokens, body + 1, end)),
      )
      .map(({ name }) => name),
  );
  const violations = [];
  for (const fn of functions) {
    if (!fn.test && !testSource.test(file)) continue;
    const { name, body, end } = fn;
    const returnType = fn.signature.match(/\) -> (?:\w+ :: )*(\w+)/)?.[1];
    const silentValue = (part) =>
      (returnType === "Result" && part === "Ok ( ( ) )") ||
      (returnType === "Option" && part === "None") ||
      (fn.test && returnType === undefined && part === "( )");
    const derived = new Set();
    const isPlatform = (condition) =>
      platform.test(condition) ||
      capability.test(condition) ||
      fixture.test(condition) ||
      hasName(condition, derived) ||
      calls(condition, predicates);
    const needsReason = (condition) =>
      isPlatform(condition) &&
      (platform.test(condition) || !checkedFixture.test(condition));
    const report = (guard, condition) =>
      violations.push({
        name,
        condition,
        line: linesFor(source, tokens[guard].offset),
      });
    function check(guard, condition, block, tail = false) {
      if (!needsReason(condition)) return;
      const close = tokens[block].mate;
      if (close <= block) return;
      const parts = statements(tokens, block + 1, close);
      if (tail && fn.test && returnType === undefined && !parts.length) {
        report(guard, condition);
        return;
      }
      const exit = parts.findIndex(
        (part, index) =>
          silentExit.test(part) ||
          (tail && index === parts.length - 1 && silentValue(part)),
      );
      if (
        exit === -1 ||
        parts.slice(0, exit).some((part) => recorder.test(part))
      )
        return;
      if (
        parts
          .slice(0, exit)
          .some((part) => /\b(?:assert\w*|panic|expect)\b/.test(part))
      )
        return;
      report(guard, condition);
    }
    for (let at = body + 1; at < end; at++) {
      const { text } = tokens[at];
      if (text === "let") {
        const after = nextBlock(tokens, at + 1);
        const condition = words(tokens, at + 1, after);
        const local = condition.match(/^(?:mut )?(\w+) = (.+)/);
        if (local && isPlatform(local[2])) derived.add(local[1]);
        if (tokens[after]?.text === "{" && tokens[after - 1].text === "else")
          check(at, condition, after);
      } else if (text === "if") {
        const block = nextBlock(tokens, at + 1);
        if (tokens[block]?.text !== "{") continue;
        const condition = words(tokens, at + 1, block);
        const next = tokens[block].mate + 1;
        const { after, fallback } = afterConditional(tokens, block);
        const tail = after === end && startsStatement(tokens, body + 1, at);
        // A whole test inside an if can do nothing without an explicit return.
        if (
          fn.test &&
          at === body + 1 &&
          (after === end ||
            (after + 1 === end && tokens[after].text === ";")) &&
          (fallback < 0 || tokens[fallback].mate === fallback + 1) &&
          needsReason(condition)
        ) {
          report(at, condition);
        } else {
          check(at, condition, block, tail);
          if (tokens[next]?.text === "else" && tokens[next + 1]?.text === "{")
            check(next, condition, next + 1, tail);
        }
      } else if (text === "match") {
        const block = nextBlock(tokens, at + 1);
        if (tokens[block]?.text !== "{") continue;
        const condition = words(tokens, at + 1, block);
        if (!needsReason(condition)) continue;
        const tail =
          tokens[block].mate + 1 === end &&
          startsStatement(tokens, body + 1, at);
        for (let arm = block + 1; arm < tokens[block].mate; arm++) {
          if (tokens[arm].text === "=" && tokens[arm + 1]?.text === ">") {
            const value = arm + 2;
            if (tokens[value]?.text === "{") {
              check(arm, condition, value, tail);
            } else {
              let stop = value + 1;
              while (stop < tokens[block].mate && tokens[stop].text !== ",") {
                if (tokens[stop].mate > stop) stop = tokens[stop].mate;
                stop++;
              }
              const part = words(tokens, value, stop);
              if (silentExit.test(part) || (tail && silentValue(part)))
                report(value, condition);
            }
          }
          if (tokens[arm].mate > arm) arm = tokens[arm].mate;
        }
      }
    }
  }
  return violations;
}
