// The app's «Настройки» in sections (ADE-73): a list of sections beside the
// open one on a wide window; on a phone the list first, then the section with
// a way back. The open section lives in the address (`?settings=<id>`), so a
// reload and the browser's back keep it.
import {
  For,
  Show,
  createSignal,
  onSettled,
  useContext,
  type Accessor,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { AccountsSettings } from "../accounts/AccountsSettings";
import { CatalogueSettings } from "../catalogue/CatalogueSettings";
import { ChevronLeft } from "../components/icons";
import { CliSessions } from "../core/CliSessions";
import { NotificationSettings } from "../core/NotificationSettings";
import { createAction, ErrorMessage, useCore } from "../core/parts";
import { ProjectsRootSettings } from "../core/ProjectsRootSettings";
import { WindowCloseSetting } from "../core/WindowClose";
import {
  ProjectsSourceContext,
  type CoreActions,
} from "../data/projects-source";
import { isRendered } from "../format";
import { LanSettings } from "../lan/LanSettings";
import { language, languages, setLanguage, strings } from "../strings";
import { screenReaderMode, setScreenReaderMode } from "../terminal/preferences";
import { developerMode, setDeveloperMode } from "./developer";
import { Dropdown } from "./Dropdown";
import {
  ChevronRight,
  CodeIcon,
  FolderIcon,
  GearIcon,
  BellIcon,
  LayersIcon,
  ShieldIcon,
  TerminalIcon,
  UsersIcon,
} from "./icons";
import { opensInPlace } from "./Sections";

const text = strings.shell;

const sectionIds = [
  "general",
  "accounts",
  "catalogue",
  "notifications",
  "access",
  "cli",
  "folder",
  "developer",
] as const;
export type SettingsSection = (typeof sectionIds)[number];

const icons: Record<SettingsSection, () => JSX.Element> = {
  general: GearIcon,
  accounts: UsersIcon,
  catalogue: LayersIcon,
  notifications: BellIcon,
  access: ShieldIcon,
  cli: TerminalIcon,
  folder: FolderIcon,
  developer: CodeIcon,
};

const param = "settings";

/** A section's name and hint; «Доступ из командной строки» names its own. */
function sectionTitle(section: SettingsSection): string {
  return section === "cli"
    ? strings.control.sessions.title
    : text.settings.sections[section];
}

function sectionHint(section: SettingsSection): string {
  return section === "cli"
    ? strings.control.sessions.sectionText
    : text.settings.sectionText[section];
}

function readPicked(): SettingsSection | null {
  const value = new URLSearchParams(location.search).get(param);
  return sectionIds.find((id) => id === value) ?? null;
}

function pickedUrl(section: SettingsSection | null): URL {
  const url = new URL(location.href);
  if (section) url.searchParams.set(param, section);
  else url.searchParams.delete(param);
  url.hash = "";
  return url;
}

function createPicked(): [
  Accessor<SettingsSection | null>,
  (next: SettingsSection | null) => void,
] {
  const [picked, setPicked] = createSignal(readPicked());
  onSettled(() => {
    const sync = () => setPicked(readPicked());
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });
  return [
    picked,
    (next) => {
      if (next === readPicked()) return;
      history.pushState(null, "", pickedUrl(next));
      setPicked(next);
    },
  ];
}

/** What a section needs the desktop core for, said once where it is missing. */
function NeedsCore(props: { section: SettingsSection }) {
  return (
    <>
      <h3>{sectionTitle(props.section)}</h3>
      <p class="settings-needs-core muted">{text.settings.needsCore}</p>
    </>
  );
}

function Switch(props: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  class?: string;
}) {
  return (
    <label class={["settings-switch", props.class]}>
      <span class="settings-switch-text">
        <span>{props.label}</span>
        <Show when={props.hint}>
          {(hint) => <span class="muted">{hint()}</span>}
        </Show>
      </span>
      <input
        type="checkbox"
        role="switch"
        checked={props.checked}
        disabled={props.disabled}
        onChange={(event) => {
          const next = event.currentTarget.checked;
          event.currentTarget.checked = props.checked;
          props.onChange(next);
        }}
      />
    </label>
  );
}

function FolderTrust(props: { core: CoreActions }) {
  const action = createAction(props.core);
  return (
    <Show when={props.core.skipFolderTrust() !== undefined}>
      <div>
        <Switch
          label={text.settings.skipFolderTrust}
          hint={text.settings.skipFolderTrustHint}
          checked={props.core.skipFolderTrust() === true}
          disabled={
            action.running() ||
            props.core.terminalClient()?.welcome.principal.kind !== "owner"
          }
          onChange={(checked) =>
            void action.run(() => props.core.setFolderTrust(checked))
          }
        />
        <Show when={action.error()}>
          {(error) => <ErrorMessage error={error()} plain />}
        </Show>
      </div>
    </Show>
  );
}

function General(props: { offerDeveloper: boolean }) {
  const core = useCore();
  return (
    <>
      <h3>{text.settings.sections.general}</h3>
      <div class="settings-group">
        <div class="language-setting settings-row">
          <span class="settings-row-text">
            <span id="settings-language-label">{text.language.label}</span>
            <span class="muted">{text.sectionText.settings}</span>
          </span>
          <Dropdown
            label={text.language.label}
            value={language()}
            options={languages.map((code) => ({
              value: code,
              label: text.language.names[code],
              lang: code,
            }))}
            onChange={setLanguage}
          />
        </div>
        <Switch
          class="terminal-screen-reader"
          label={strings.terminal.screenReader}
          checked={screenReaderMode()}
          onChange={setScreenReaderMode}
        />
        <Show when={core} keyed>
          {(actions) => <FolderTrust core={actions} />}
        </Show>
        <Show when={props.offerDeveloper}>
          <Switch
            label={text.settings.developerMode}
            hint={text.settings.developerModeHint}
            checked={developerMode()}
            onChange={setDeveloperMode}
          />
        </Show>
      </div>
      <Show
        when={core && core.closeBehavior() !== undefined ? core : undefined}
      >
        {(actions) => (
          <WindowCloseSetting
            behavior={actions().closeBehavior() ?? "keep"}
            disabled={actions().connection().state !== "live"}
            save={(behavior) => actions().setCloseBehavior(behavior)}
          />
        )}
      </Show>
    </>
  );
}

export function SettingsPage(props: {
  /** The developer tools: the demo data switch and the demo terminal link. */
  developer?: JSX.Element;
  /** Demo data is on screen: the developer section stays, the way back. */
  developerShown?: boolean;
}) {
  const source = useContext(ProjectsSourceContext);
  const core = source.core;
  const [picked, pick] = createPicked();
  const developer = () =>
    props.developer !== undefined &&
    (props.developerShown === true || developerMode());
  // S11-f: «Навыки и MCP» runs on demo data until the catalogue's wire
  // (S11-j, S11-b) lands; keep the catalogue in demo mode even when
  // the preview supplies simulated core actions for other settings.
  const sections = () =>
    sectionIds.filter(
      (id) =>
        (id !== "developer" || developer()) &&
        (id !== "catalogue" || !core || props.developerShown) &&
        // control.md section 10: a source without role control has no sessions.
        (id !== "cli" || source.control !== undefined),
    );
  const shown = (): SettingsSection => {
    const current = picked();
    return current && sections().includes(current) ? current : "general";
  };
  let content: HTMLDivElement | undefined;
  const focusTitle = () =>
    requestAnimationFrame(() => {
      const title = content?.querySelector<HTMLElement>("h3");
      if (!title) return;
      title.tabIndex = -1;
      title.focus();
    });

  const body = (section: SettingsSection): JSX.Element => {
    switch (section) {
      case "general":
        return (
          <General
            offerDeveloper={
              props.developer !== undefined && props.developerShown !== true
            }
          />
        );
      case "accounts":
        return core ? <AccountsSettings /> : <NeedsCore section={section} />;
      case "catalogue":
        return <CatalogueSettings />;
      case "notifications":
        return core ? (
          <NotificationSettings />
        ) : (
          <NeedsCore section={section} />
        );
      case "access":
        return core ? (
          <>
            <h3>{text.settings.sections.access}</h3>
            <LanSettings />
          </>
        ) : (
          <NeedsCore section={section} />
        );
      case "cli":
        return <CliSessions />;
      case "folder":
        return core ? (
          <ProjectsRootSettings />
        ) : (
          <NeedsCore section={section} />
        );
      case "developer":
        return (
          <>
            <h3>{text.settings.sections.developer}</h3>
            <div class="settings-group settings-developer">
              {props.developer}
            </div>
          </>
        );
    }
  };

  return (
    <div class="settings" data-picked={picked() ? "" : undefined}>
      <nav class="settings-nav" aria-label={text.settings.navLabel}>
        <ul>
          <For each={sections()}>
            {(section) => {
              const Icon = icons[section];
              return (
                <li>
                  <a
                    class="settings-link"
                    href={
                      pickedUrl(section).pathname + pickedUrl(section).search
                    }
                    aria-current={shown() === section ? "page" : undefined}
                    data-settings-section={section}
                    onClick={(event) => {
                      if (!opensInPlace(event)) return;
                      event.preventDefault();
                      pick(section);
                      focusTitle();
                    }}
                  >
                    <Icon />
                    <span class="settings-link-text">
                      <span class="settings-link-title">
                        {sectionTitle(section)}
                      </span>
                      <span class="settings-link-hint">
                        {sectionHint(section)}
                      </span>
                    </span>
                    <ChevronRight />
                  </a>
                </li>
              );
            }}
          </For>
        </ul>
      </nav>
      <div
        class="settings-content"
        ref={(element) => (content = element)}
        data-settings-open={shown()}
      >
        <a
          class="settings-back"
          href={pickedUrl(null).pathname + pickedUrl(null).search}
          onClick={(event) => {
            if (!opensInPlace(event)) return;
            event.preventDefault();
            const from = shown();
            pick(null);
            requestAnimationFrame(() => {
              const link = document.querySelector<HTMLElement>(
                `[data-settings-section="${from}"]`,
              );
              if (link && isRendered(link)) link.focus();
            });
          }}
        >
          <ChevronLeft />
          {text.settings.back}
        </a>
        <section class="settings-section" data-settings={shown()}>
          {body(shown())}
        </section>
      </div>
    </div>
  );
}
