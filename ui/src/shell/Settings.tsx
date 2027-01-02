// The app's «Настройки» in sections (ADE-73): a list of sections beside the
// open one on a wide window; on a phone the list first, then the section with
// a way back. The open section lives in the address (`?settings=<id>`), so a
// reload and the browser's back keep it.
import {
  For,
  Show,
  createEffect,
  createMemo,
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
import { CleanupSettings } from "../core/CleanupSettings";
import { DocumentLanguageSetting } from "../core/DocumentLanguageSetting";
import { CliSessions } from "../core/CliSessions";
import { DailyBackupSettings } from "../core/DailyBackups";
import { EditorSetting } from "../core/Editor";
import { NewRolesPermission } from "../core/NewRolesPermission";
import { NotificationSettings } from "../core/NotificationSettings";
import { PickPolicySettings } from "../core/PickPolicySettings";
import {
  createAction,
  createAnswerView,
  ActionError,
  ErrorMessage,
  useCore,
} from "../core/parts";
import {
  pickPolicySetting,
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
import { SpeechSettings } from "../speech/SpeechSettings";
import { pollRead } from "../usage/refresh";
import {
  TerminalFontSetting,
  TerminalSizeSetting,
} from "../terminal/LookSettings";
import { optionAsMeta, screenReaderMode } from "../terminal/preferences";
import { isMacOS } from "../terminal/word-keys";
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
  SpeakerIcon,
  TerminalIcon,
  UsersIcon,
} from "./icons";
import { opensInPlace } from "./Sections";
import { isThemeChoice, themeChoice } from "./themes";

const text = strings.shell;

const sectionOrder = [
  "general",
  "accounts",
  pickPolicySetting,
  "catalogue",
  "notifications",
  "speech",
  "access",
  "cli",
  "folder",
  "developer",
] as const;
export type SettingsSection = (typeof sectionOrder)[number];
const sectionIds = sectionOrder.filter(
  (section) =>
    section === "speech" ||
    settingsRegistry.some((setting) => setting.section === section),
);

const icons: Record<SettingsSection, () => JSX.Element> = {
  general: GearIcon,
  accounts: UsersIcon,
  [pickPolicySetting]: LayersIcon,
  catalogue: LayersIcon,
  notifications: BellIcon,
  speech: SpeakerIcon,
  access: ShieldIcon,
  cli: TerminalIcon,
  folder: FolderIcon,
  developer: CodeIcon,
};

const param = "settings";

/**
 * The sections «Настройки» shows: the developer's only with its tools on;
 * «Навыки и MCP» runs on demo data until the catalogue's wire (S11-j,
 * S11-b) lands, so on a core only with demo data shown (S11-f); model
 * selection only to the owner (ADE-304); and command line access only from
 * a source with role control (control.md section 10).
 */
export function shownSettingsSections(facts: {
  developer: boolean;
  core: boolean;
  developerShown: boolean;
  control: boolean;
  owner: boolean;
  speech?: boolean;
}): SettingsSection[] {
  return sectionIds.filter(
    (id) =>
      (id !== "developer" || facts.developer) &&
      (id !== "catalogue" || !facts.core || facts.developerShown) &&
      (id !== pickPolicySetting || facts.owner) &&
      (id !== "speech" || facts.speech === true) &&
      (id !== "cli" || facts.control),
  );
}

/** A section's name and hint; «Доступ из командной строки» names its own. */
export function sectionTitle(section: SettingsSection): string {
  if (section === pickPolicySetting) return settingText(section, "label");
  if (section === "speech") return strings.speech.title;
  return section === "cli"
    ? settingText("cli_sessions", "label")
    : text.settings.sections[section];
}

function sectionHint(section: SettingsSection): string {
  if (section === "speech") return strings.speech.hint;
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
  url.searchParams.delete("account_key");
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
            void action.run(() => props.core.setFolderTrust(checked), "shown")
          }
        />
        <ActionError action={action} plain />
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

function General(props: { offerDeveloper: boolean; panelKey: string }) {
  const core = useCore();
  const action = createAction(core);
  const answer = createAnswerView(action.error, action.running);
  onSettled(() => {
    if (!core) return;
    return pollRead(2000, (signal) => {
      if (core.closeBehavior() !== undefined)
        return core.readCloseStatus(true, signal);
    });
  });
  const save = (
    id: Parameters<typeof savePreference>[1],
    value: Parameters<typeof savePreference>[2],
  ) => {
    answer.pressed(id);
    void action.run(() => savePreference(core, id, value), "shown");
  };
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
          onChange={(value) => save("language", value)}
        />
      </div>
    ),
    document_language: () => core && <DocumentLanguageSetting core={core} />,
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
          onChange={(value) => save("theme", value)}
        />
      </div>
    ),
    terminal_size: () => <TerminalSizeSetting />,
    terminal_font: () => <TerminalFontSetting />,
    editor: () => <EditorSetting />,
    terminal_screen_reader: () => (
      <SettingsSwitch
        class="terminal-screen-reader"
        label={settingText("terminal_screen_reader", "label")}
        hint={settingText("terminal_screen_reader", "description")}
        checked={screenReaderMode()}
        disabled={action.running()}
        onChange={(checked) => save("terminal_screen_reader", checked)}
      />
    ),
    // Only macOS has the choice (platform.md 8); elsewhere Alt always sends
    // ESC, and an iPhone or an iPad gets no row.
    terminal_option_as_meta: () =>
      isMacOS(navigator) && (
        <SettingsSwitch
          class="terminal-option-as-meta"
          label={settingText("terminal_option_as_meta", "label")}
          hint={settingText("terminal_option_as_meta", "description")}
          checked={optionAsMeta()}
          disabled={action.running()}
          onChange={(checked) => save("terminal_option_as_meta", checked)}
        />
      ),
    skip_folder_trust: () => core && <FolderTrust core={core} />,
    new_roles_permission: () => core && <NewRolesPermission core={core} />,
    start_at_login: () => <StartAtLoginSettings />,
    developer_mode: () => (
      <Show when={props.offerDeveloper}>
        <SettingsSwitch
          class="developer-mode-setting"
          label={settingText("developer_mode", "label")}
          hint={settingText("developer_mode", "description")}
          checked={developerMode()}
          disabled={action.running()}
          onChange={(checked) => save("developer_mode", checked)}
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
          {(setting) => (
            <>
              {rows[setting.id]?.()}
              <Show when={answer.at(setting.id) && action.error()}>
                {(error) => (
                  <ErrorMessage error={error()} plain place={answer.place} />
                )}
              </Show>
            </>
          )}
        </For>
      </div>
      <Show
        when={core && core.closeBehavior() !== undefined ? core : undefined}
      >
        {(actions) => (
          <WindowCloseSetting
            behavior={actions().closeBehavior() ?? "keep"}
            disabled={!actions().terminalClient()}
            save={(behavior) => actions().setCloseBehavior(behavior)}
          />
        )}
      </Show>
      <Show when={props.panelKey} keyed>
        <DailyBackupSettings />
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
  const [owner, setOwner] = createSignal(false);
  createEffect(
    () => core?.terminalClient()?.welcome.principal.kind,
    (principal) => {
      if (principal) setOwner(principal === "owner");
    },
  );
  const developer = () =>
    props.developer !== undefined &&
    (props.developerShown === true || developerMode());
  const speechClient = () => {
    const client = core?.terminalClient();
    return client?.welcome.principal.kind === "owner" &&
      client.welcome.features.includes("speech")
      ? client
      : undefined;
  };
  const sections = () =>
    shownSettingsSections({
      developer: developer(),
      core: Boolean(core),
      developerShown: props.developerShown === true,
      control: source.control !== undefined,
      owner: owner(),
      speech: Boolean(speechClient()),
    });
  // The sections change once the core is live; the open one is not drawn anew.
  const shown = createMemo((): SettingsSection => {
    const current = picked();
    return current && sections().includes(current) ? current : "general";
  });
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
            panelKey={picked() ?? "default"}
            offerDeveloper={
              props.developer !== undefined && props.developerShown !== true
            }
          />
        );
      case "accounts":
        return core ? <AccountsSettings /> : <NeedsCore section={section} />;
      case pickPolicySetting:
        return core && <PickPolicySettings core={core} />;
      case "catalogue":
        return <CatalogueSettings />;
      case "notifications":
        return core ? (
          <NotificationSettings />
        ) : (
          <NeedsCore section={section} />
        );
      case "speech":
        return (
          <Show when={speechClient()} keyed>
            {(client) => <SpeechSettings client={client} />}
          </Show>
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
          <>
            <ProjectsRootSettings />
            <CleanupSettings core={core} />
          </>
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
