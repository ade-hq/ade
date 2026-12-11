// «Настройки → Навыки и MCP» (ADE-101 mock, demo data only): one set of
// skills, rules and MCP servers for every agent, what adehq found of the
// owner's own Rulesync and Basic Memory, and each account folder's version.
import { For, Show, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { useNotice } from "../shell/notice";
import { Switch } from "../shell/Settings";
import { strings } from "../strings";
import {
  catalogue,
  setMemoryDefault,
  setRuleSet,
  setServer,
  setSkillSet,
  type Home,
} from "./demo";
import "./catalogue.css";

const text = strings.catalogue;

function Group(props: { title: string; children: JSX.Element }) {
  const id = createUniqueId();
  return (
    <section class="catalogue-group" aria-labelledby={id}>
      <h4 id={id}>{props.title}</h4>
      <div class="settings-group">{props.children}</div>
    </section>
  );
}

function Fact(props: {
  title: string;
  detail: string;
  children?: JSX.Element;
}) {
  return (
    <div class="settings-row">
      <span class="settings-row-text">
        <span>{props.title}</span>
        <span class="muted">{props.detail}</span>
      </span>
      {props.children}
    </div>
  );
}

function homeStatus(home: Home): string {
  switch (home.state.kind) {
    case "written":
      return text.homes.written(home.state.revision);
    case "waiting":
      return text.homes.waiting(home.state.running);
    case "external":
      return text.homes.external;
  }
}

export function CatalogueSettings() {
  const notice = useNotice();
  return (
    <>
      <h3>{text.title}</h3>
      <p class="muted catalogue-intro">{text.intro}</p>
      <p class="muted catalogue-intro">{text.demo}</p>

      <Group title={text.found.title}>
        <Fact
          title={text.found.rulesync(catalogue.found.rulesync.version)}
          detail={text.found.rulesyncText(catalogue.found.rulesync.path)}
        />
        <Fact
          title={text.found.memory(catalogue.found.memory.version)}
          detail={text.found.memoryText}
        />
        <Fact
          title={text.found.own}
          detail={text.found.ownText(
            catalogue.found.own.skills,
            catalogue.found.own.rules,
            catalogue.found.own.servers,
          )}
        />
      </Group>

      <Group title={text.skills.title}>
        <For each={catalogue.skills}>
          {(set) => (
            <Switch
              label={set.name}
              hint={text.skills.count(set.skills)}
              checked={set.on}
              onChange={(on) => setSkillSet(set.id, on)}
            />
          )}
        </For>
      </Group>

      <Group title={text.rules.title}>
        <For each={catalogue.rules}>
          {(set) => (
            <Switch
              label={set.name}
              hint={text.rules.count(set.files)}
              checked={set.on}
              onChange={(on) => setRuleSet(set.id, on)}
            />
          )}
        </For>
      </Group>

      <Group title={text.servers.title}>
        <For each={catalogue.servers}>
          {(server) => (
            <Switch
              label={server.id}
              hint={server.on ? text.servers.on : text.servers.off}
              checked={server.on}
              onChange={(on) => setServer(server.id, on)}
            />
          )}
        </For>
      </Group>

      <Group title={text.memory.title}>
        <Switch
          label={text.memory.label}
          hint={text.memory.hint}
          checked={catalogue.memory}
          onChange={setMemoryDefault}
        />
      </Group>

      <Group title={text.homes.title}>
        <For each={catalogue.homes}>
          {(home) => (
            <div class="settings-row" data-home={home.id}>
              <span class="settings-row-text">
                <span translate="no">
                  <ClientName client={home.client}>{home.name}</ClientName>
                </span>
                <span class="muted">{homeStatus(home)}</span>
              </span>
              <Show when={home.state.kind === "waiting"}>
                <button
                  type="button"
                  onClick={() => notice.say(text.homes.restartNotice)}
                >
                  {text.homes.restart}
                </button>
              </Show>
            </div>
          )}
        </For>
      </Group>
    </>
  );
}
