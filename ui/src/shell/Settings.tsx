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
import { SettingsSwitch } from "../components/SettingsSwitch";
import { CliSessions } from "../core/CliSessions";
import { NotificationSettings } from "../core/NotificationSettings";
import { createAction, ErrorMessage, useCore } from "../core/parts";
import {
  settingText,
  settingsRegistry,
  settingsSummary,
} from "../core/settings-registry";
import { savePreference } from "../core/settings-preferences";
import { ProjectsRootSettings } from "../core/ProjectsRootSettings";
import { StartAtLoginSettings } from "../core/StartAtLoginSettings";
import { WindowCloseSetting } from "../core/WindowClose";
import {
  ProjectsSourceContext,
  type CoreActions,
} from "../data/projects-source";
import { isRendered } from "../format";
import { LanSettings } from "../lan/LanSettings";
import { language, strings } from "../strings";
import { screenReaderMode } from "../terminal/preferences";
import { developerMode } from "./developer";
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
import { isThemeChoice, themeChoice } from "./themes";

const text = strings.shell;

const sectionOrder = [
  "general",
  "accounts",
  "catalogue",
  "notifications",
  "access",
  "cli",
  "folder",
  "developer",
] as const;
export type SettingsSection = (typeof sectionOrder)[number];
const sectionIds = sectionOrder.filter((section) =>
  settingsRegistry.some((setting) => setting.section === section),
);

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
    ? settingText("cli_sessions", "label")
    : text.settings.sections[section];
}

function sectionHint(section: SettingsSection): string {
  return settingsSummary(section);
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

function FolderTrust(props: { core: CoreActions }) {
  const action = createAction(props.core);
  return (
    <Show when={props.core.skipFolderTrust() !== undefined}>
      <div>
        <SettingsSwitch
          label={settingText("skip_folder_trust", "label")}
          hint={settingText("skip_folder_trust", "description")}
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

function languageOptions() {
  const allowed = settingsRegistry.find(
    (setting) => setting.id === "language",
  )?.allowed;
  return (Array.isArray(allowed) ? allowed : []).flatMap((code) =>
    code === "en" || code === "ru"
      ? [{ value: code, label: text.language.names[code], lang: code }]
      : [],
  );
}

/** «Тёмная», «Светлая», «Как в системе», in the registry's order (ADE-204). */
function themeOptions() {
  const allowed = settingsRegistry.find(
    (setting) => setting.id === "theme",
  )?.allowed;
  return (Array.isArray(allowed) ? allowed : []).flatMap((choice) =>
    isThemeChoice(choice)
      ? [{ value: choice, label: text.theme.names[choice] }]
      : [],
  );
}

function General(props: { offerDeveloper: boolean }) {
  const core = useCore();
  const action = createAction(core);
  onSettled(() => {
    if (!core) return;
    const timer = setInterval(() => {
      if (core.closeBehavior() !== undefined)
        void core.readCloseStatus().catch(() => undefined);
    }, 2000);
    return () => clearInterval(timer);
  });
  const rows: Record<string, () => JSX.Element> = {
    language: () => (
      <div class="language-setting settings-row">
        <span class="settings-row-text">
          <span id="settings-language-label">
            {settingText("language", "label")}
          </span>
          <span class="muted">{settingText("language", "description")}</span>
        </span>
        <Dropdown
          label={settingText("language", "label")}
          value={language()}
          disabled={action.running()}
          options={languageOptions()}
          onChange={(value) =>
            void action.run(() => savePreference(core, "language", value))
          }
        />
      </div>
    ),
    theme: () => (
      <div class="theme-setting settings-row">
        <span class="settings-row-text">
          <span id="settings-theme-label">{settingText("theme", "label")}</span>
          <span class="muted">{settingText("theme", "description")}</span>
        </span>
        <Dropdown
          label={settingText("theme", "label")}
          value={themeChoice()}
          disabled={action.running()}
          options={themeOptions()}
          onChange={(value) =>
            void action.run(() => savePreference(core, "theme", value))
          }
        />
      </div>
    ),
    terminal_screen_reader: () => (
      <SettingsSwitch
        class="terminal-screen-reader"
        label={settingText("terminal_screen_reader", "label")}
        hint={settingText("terminal_screen_reader", "description")}
        checked={screenReaderMode()}
        disabled={action.running()}
        onChange={(checked) =>
          void action.run(() =>
            savePreference(core, "terminal_screen_reader", checked),
          )
        }
      />
    ),
    skip_folder_trust: () => core && <FolderTrust core={core} />,
    start_at_login: () => <StartAtLoginSettings />,
    developer_mode: () => (
      <Show when={props.offerDeveloper}>
        <SettingsSwitch
          class="developer-mode-setting"
          label={settingText("developer_mode", "label")}
          hint={settingText("developer_mode", "description")}
          checked={developerMode()}
          disabled={action.running()}
          onChange={(checked) =>
            void action.run(() =>
              savePreference(core, "developer_mode", checked),
            )
          }
        />
      </Show>
    ),
  };
  return (
    <>
      <h3>{text.settings.sections.general}</h3>
      <div class="settings-group">
        <For
          each={settingsRegistry.filter(
            (setting) => setting.section === "general",
          )}
        >
          {(setting) => rows[setting.id]?.()}
        </For>
        <Show when={action.error()}>
          {(error) => <ErrorMessage error={error()} plain />}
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
