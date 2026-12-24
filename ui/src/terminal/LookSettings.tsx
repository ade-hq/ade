// ADE-463: the rows «Размер текста в терминале» and «Шрифт терминала» of the
// general settings. Both hold for this device alone.
import { Show, createSignal, createUniqueId } from "solid-js";
import { detectPlatform, keysLabel } from "../actions/keys";
import { settingText } from "../core/settings-registry";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";
import { knownFonts, tryFont, usualFont } from "./look";
import {
  setTerminalFont,
  setTerminalSize,
  terminalFont,
  terminalSize,
} from "./preferences";
import { textSizes } from "./size";

const text = strings.terminal.look;
/** The choice that shows the field; no font of the list has this name. */
const OTHER = "other";

export function TerminalSizeSetting() {
  const label = () => settingText("terminal_size", "label");
  // A phone has no such keys.
  const keys = () => {
    if (window.matchMedia("(pointer: coarse)").matches) return "";
    const platform = detectPlatform(navigator);
    return ` ${text.keys(
      platform === "mac" ? "⌘" : "Ctrl",
      keysLabel({ modifiers: ["command"], key: "0" }, platform),
    )}`;
  };
  return (
    <div class="settings-row terminal-size-setting">
      <span class="settings-row-text">
        <span>{label()}</span>
        <span class="muted">
          {settingText("terminal_size", "description")}
          {keys()}
        </span>
      </span>
      <Dropdown
        label={label()}
        value={String(terminalSize())}
        options={textSizes.map((size) => ({
          value: String(size),
          label: text.percent(size, size === 100),
        }))}
        onChange={(value) => {
          const size = textSizes.find((each) => String(each) === value);
          if (size) setTerminalSize(size);
        }}
      />
    </div>
  );
}

export function TerminalFontSetting() {
  const label = () => settingText("terminal_font", "label");
  const button = createUniqueId();
  const hint = createUniqueId();
  const refusal = createUniqueId();
  const found = knownFonts.filter((name) => typeof tryFont(name) === "object");
  const refusalOf = (name: string) => {
    const tried = name ? tryFont(name) : undefined;
    return typeof tried === "string" ? { name, why: tried } : undefined;
  };
  const saved = terminalFont();
  const [other, setOther] = createSignal(
    saved !== "" && !found.includes(saved),
  );
  const [name, setName] = createSignal(other() ? saved : "");
  // A font chosen here earlier can be gone from the device.
  const [refused, setRefused] = createSignal(refusalOf(saved));

  const refusedText = () => {
    const now = refused();
    return now && text[now.why](now.name);
  };

  const options = (): DropdownOption<string>[] => [
    { value: "", label: text.usual(usualFont), font: usualFont },
    ...found.map((font) => ({ value: font, label: font, font })),
    { value: OTHER, label: text.other },
  ];

  function choose(value: string) {
    setRefused(undefined);
    setOther(value === OTHER);
    if (value !== OTHER) setTerminalFont(value);
  }

  function apply(event: SubmitEvent) {
    event.preventDefault();
    const wanted = name().trim();
    const why = refusalOf(wanted);
    setRefused(why);
    if (why) return;
    // CSS takes the name of a font in any letter case; the list has one.
    const listed = [usualFont, ...found].find(
      (font) => font.toLowerCase() === wanted.toLowerCase(),
    );
    setTerminalFont(listed === usualFont ? "" : (listed ?? wanted));
    if (wanted && !listed) return;
    // The list names the font now, as it does after a reload. The field goes
    // away with its button; the focus stays in the row.
    setOther(false);
    document.getElementById(button)?.focus();
  }

  return (
    <div class="settings-row terminal-font-setting">
      <span class="settings-row-text">
        <span>{label()}</span>
        <span class="muted">{settingText("terminal_font", "description")}</span>
      </span>
      <div class="terminal-font-choice">
        <Dropdown
          id={button}
          label={label()}
          value={other() ? OTHER : terminalFont()}
          options={options()}
          onChange={choose}
        />
        <Show when={other()}>
          <form class="core-form" onSubmit={apply}>
            <input
              type="text"
              aria-label={label()}
              aria-describedby={`${hint} ${refusal}`}
              aria-invalid={refused() ? "true" : undefined}
              autocomplete="off"
              autocapitalize="off"
              spellcheck={false}
              value={name()}
              onInput={(event) => setName(event.currentTarget.value)}
            />
            <p id={hint} class="muted">
              {text.nameHint(usualFont)}
            </p>
            <p id={refusal} class="core-error" role="alert">
              {refusedText()}
            </p>
            <div class="core-form-actions">
              <button type="submit" class="primary">
                {text.apply}
              </button>
            </div>
          </form>
        </Show>
      </div>
    </div>
  );
}
