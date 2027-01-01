// The app's one dropdown (ADE-73): a select-only combobox in the WAI-ARIA
// pattern. Focus stays on the button, which names the active option with
// aria-activedescendant; the arrows, Home, End, Enter, Space, Escape, Tab and
// typing a label's first letters work as in a native select. Beside its
// button on a wide window, a bottom sheet on a phone. A `name` adds a hidden
// input, so a form reads the value as it read the native select's.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { probe, timed } from "../ade-1238";
import { strings } from "../strings";
import { ChevronDown } from "./icons";
import { pointerMoved } from "./pointer-moved";
import { Saving } from "./Saving";
import "./dropdown.css";

export interface DropdownOption<T extends string> {
  value: T;
  label: string;
  /** A heading the option is listed under; options of one group are adjacent. */
  group?: string;
  groupHint?: string;
  /** Keep this option visible in search even when its group is collapsed. */
  searchOnly?: boolean;
  /** A second line, such as why the option is unavailable. */
  hint?: string;
  title?: string;
  /** Detail for the label itself, also read on the selected value. */
  description?: string;
  disabled?: boolean;
  /** The label's language, when it differs from the page's. */
  lang?: string;
  /** The label names a font and is written in it. */
  font?: string;
  icon?: () => JSX.Element;
}

type Group<T extends string> = {
  /** Keeps the group, and so its rows, while the options are read anew. */
  key: string;
  label: string | undefined;
  options: { option: DropdownOption<T>; index: number }[];
};

const labelFont = (option: { font?: string } | undefined) =>
  option?.font && `"${option.font}", monospace`;

/** Room the popup wants below its button before it opens upward instead. */
const roomBelow = 200;
/** The most a menu stands high, in rem, as dropdown.css says. */
const menuHigh = 22;

export function Dropdown<T extends string>(props: {
  /** The button's id: a `<label for>` with it names the dropdown. */
  id?: string;
  /** The name read aloud and shown over the phone sheet. */
  label: string;
  /** Hide the label visually; it still names the button. */
  labelledBy?: string;
  value: T;
  options: readonly DropdownOption<T>[];
  onChange: (value: T) => void;
  name?: string;
  disabled?: boolean;
  /**
   * The choice is being saved: nothing opens or changes, and the button keeps
   * the focus, which a disabled one loses together with its panel's keys.
   */
  busy?: boolean;
  /**
   * What was just chosen here is on its way to the core. The field shows it, and goes back to
   * `value` when this ends; `value` alone would look as if the choice had not been taken.
   */
  saving?: boolean;
  describedBy?: string;
  /** The form was sent without a value that this field needs. */
  invalid?: boolean;
  /** Fields that shorten their value still show the whole label on hover. */
  fullValueTitle?: boolean;
  /** Show the selected option's description under the field. */
  showSelectedDescription?: boolean;
  /** Whether the selected option's detail also describes the control itself. */
  describeSelectedOption?: (value: T) => boolean;
  class?: string;
  onOpen?: () => void;
  onClose?: () => void;
  footer?: () => JSX.Element;
  /**
   * Stands under the open list and only there. The list keeps its own shape,
   * a sheet on a phone; a `footer` ties it to the field and its width.
   */
  note?: () => JSX.Element;
  /** The last line of the list, which scrolls with its options and is none. */
  tail?: () => JSX.Element;
  /** Open below the field at its exact width, including on phones. */
  anchored?: boolean;
  /** While rows lie below, the open list ends in the middle of one. */
  cutRow?: boolean;
  search?: { label: string; empty: string; action?: () => JSX.Element };
  /** Keep the label as the option name and read the hint separately. */
  describeHints?: boolean;
  /** The room below which this popup may choose the upper side. */
  minRoomBelow?: number;
  /** Text for a field with no selection. No option is added. */
  allowEmpty?: string;
  /** Optional label rendering that keeps the option's full text for typing. */
  renderLabel?: (
    option: DropdownOption<T>,
    place: "field" | "row",
  ) => JSX.Element;
}) {
  const ownId = createUniqueId();
  const buttonId = () => props.id ?? ownId;
  const listId = createUniqueId();
  const descriptionId = createUniqueId();
  const optionId = (index: number) => `${listId}-${String(index)}`;
  const [open, setOpen] = createSignal(false);
  const [activeValue, setActiveValue] = createSignal<T>();
  const [place, setPlace] = createSignal<JSX.CSSProperties>({});
  const [closedHeight, setClosedHeight] = createSignal(0);
  const [showsWholeRow, setShowsWholeRow] = createSignal(true);
  const menuHidden = () =>
    place()["--dropdown-shown"] === "hidden" ||
    (place()["--dropdown-top"] === "auto" &&
      props.footer !== undefined &&
      !showsWholeRow());
  let root: HTMLDivElement | undefined;
  let button: HTMLButtonElement | undefined;
  let popup: HTMLDivElement | undefined;
  let menu: HTMLDivElement | undefined;
  let list: HTMLDivElement | undefined;
  let searchInput: HTMLInputElement | undefined;
  let focusSearch = false;
  const [search, setSearch] = createSignal("");
  const visibleOptions = createMemo(() => {
    if (!props.search) return props.options;
    const terms = search()
      .trim()
      .toLocaleLowerCase(strings.locale)
      .split(/\s+/)
      .filter(Boolean);
    return props.options.filter((option) => {
      if (!terms.length) return !option.searchOnly;
      const text = [option.label, option.description, option.group]
        .filter(Boolean)
        .join(" ")
        .toLocaleLowerCase(strings.locale);
      return terms.every((term) => text.includes(term));
    });
  });
  let typed = "";
  let typedAt = 0;
  // The press on a row, by its value, until its click or the next press.
  let press: T | undefined;

  const [chosen, setChosen] = createSignal<{ value: T }>();
  const value = () => {
    const made = props.saving ? chosen() : undefined;
    return made ? made.value : props.value;
  };
  createEffect(
    () => chosen() !== undefined && !props.saving,
    (over) => {
      if (over) setChosen(undefined);
    },
  );

  const selectedIndex = createMemo(() => {
    const index = visibleOptions().findIndex(
      (option) => option.value === value(),
    );
    return props.allowEmpty || props.search ? index : Math.max(0, index);
  });
  const active = () => {
    const index = visibleOptions().findIndex(
      (option) => option.value === activeValue() && !option.disabled,
    );
    return index === -1 ? first() : index;
  };
  const setActive = (index: number) =>
    setActiveValue(() => visibleOptions()[index]?.value);
  const selected = () =>
    props.search
      ? props.options.find((option) => option.value === value())
      : visibleOptions()[selectedIndex()];
  const emptyLabel = () => (selected() ? undefined : props.allowEmpty);
  const description = () => selected()?.description;
  const controlDescription = () =>
    (props.describeSelectedOption?.(value()) ?? true)
      ? description()
      : undefined;
  const describesWithHint = (option: DropdownOption<T>) =>
    props.showSelectedDescription &&
    !!option.description &&
    option.hint === option.description;
  const hintId = (index: number) => `${optionId(index)}-hint`;
  const describedBy = () =>
    [
      props.describedBy,
      emptyLabel() || controlDescription() ? descriptionId : undefined,
    ]
      .filter(Boolean)
      .join(" ") || undefined;
  const groups = createMemo(() => {
    const result: Group<T>[] = [];
    // The options without a heading can stand in several places.
    const runs = new Map<string | undefined, number>();
    visibleOptions().forEach((option, index) => {
      const last = result.at(-1);
      if (last && last.label === option.group)
        last.options.push({ option, index });
      else {
        const run = runs.get(option.group) ?? 0;
        runs.set(option.group, run + 1);
        result.push({
          key: JSON.stringify([option.group ?? null, run]),
          label: option.group,
          options: [{ option, index }],
        });
      }
    });
    return result;
  });

  const usable = (index: number) => {
    const option = visibleOptions()[index];
    return option !== undefined && !option.disabled;
  };
  const step = (from: number, by: 1 | -1) => {
    for (
      let index = from + by;
      index >= 0 && index < visibleOptions().length;
      index += by
    )
      if (usable(index)) return index;
    return from;
  };
  const first = () => step(-1, 1);
  const last = () => step(visibleOptions().length, -1);

  /**
   * Where the room above the field begins: the top of what it scrolls in, and
   * under the headings that stand stuck over it there.
   */
  const ceiling = (field: DOMRect) => {
    let edge = 0;
    for (let node = button?.parentElement; node; node = node.parentElement) {
      if (!/auto|scroll/.test(getComputedStyle(node).overflowY)) continue;
      edge = Math.max(0, node.getBoundingClientRect().top);
      break;
    }
    const x = field.left + field.width / 2;
    for (let y = edge + 1; y < field.top; y += 8) {
      let node: Element | null | undefined = document
        .elementsFromPoint(x, y)
        .find((element) => !root?.contains(element));
      while (node && !/sticky|fixed/.test(getComputedStyle(node).position))
        node = node.parentElement;
      // What stands around the field itself is no heading over it. A heading
      // still is one when the field has scrolled behind it.
      if (node && !node.contains(button ?? null)) {
        const bar = node.getBoundingClientRect();
        // A heading hangs on what is already over the field: a thing fixed in
        // the middle of the way is none.
        if (bar.top <= edge + 1) edge = Math.max(edge, bar.bottom);
      }
    }
    return edge;
  };

  // The side of a menu with a footer on its field, chosen once at its opening.
  let footerUp = false;
  /** Measure the list and its footer before choosing the side. */
  const measureFooterMenu = () => {
    if (props.anchored || !props.footer || !button || !list || !popup)
      return { up: false, short: false };
    let box = button.getBoundingClientRect();
    let below = window.innerHeight - box.bottom;
    // The rows wrap as they will in a menu as wide as its field.
    popup.style.setProperty("--dropdown-width", `${String(box.width)}px`);
    const rowsHeight = list.scrollHeight;
    const short = props.search
      ? visibleOptions().length <= 4
      : rowsHeight <= roomBelow;
    const needed = Math.min(
      // All the rows, with what stands around them.
      rowsHeight + popup.offsetHeight - list.clientHeight,
      menuHigh *
        parseFloat(getComputedStyle(document.documentElement).fontSize),
    );
    const missing = Math.ceil(needed - (below - 12));
    // Move a short list's field only if it can stay visible and gain all the room.
    if (short && missing > 0 && box.top - ceiling(box) >= missing) {
      for (let node = button.parentElement; node; node = node.parentElement) {
        if (
          node !== document.scrollingElement &&
          !/auto|scroll/.test(getComputedStyle(node).overflowY)
        )
          continue;
        if (node.scrollHeight - node.clientHeight - node.scrollTop < missing)
          continue;
        node.scrollBy({ top: missing, behavior: "instant" });
        box = button.getBoundingClientRect();
        below = window.innerHeight - box.bottom;
        break;
      }
    }
    return {
      up: needed > below - 12 && box.top - ceiling(box) - 8 > below - 12,
      short,
    };
  };

  /** What a list stands high with its frame and the marked row, whole. */
  const leastHigh = () => {
    if (!list) return 0;
    const style = getComputedStyle(list);
    const beforeList =
      menu && props.search
        ? list.getBoundingClientRect().top - menu.getBoundingClientRect().top
        : 0;
    return [
      style.paddingTop,
      style.paddingBottom,
      style.borderTopWidth,
      style.borderBottomWidth,
    ].reduce(
      (sum, side) => sum + parseFloat(side),
      beforeList + (rowAt(active())?.getBoundingClientRect().height ?? 0),
    );
  };

  const position = () => {
    if (!button) return;
    const box = button.getBoundingClientRect();
    const below = window.innerHeight - box.bottom;
    // Above the field, under the headings, there may be no room left at all.
    const underHeadings = () => Math.max(0, box.top - ceiling(box) - 8);
    let up: boolean;
    let above = box.top - 12;
    if (props.footer) {
      up = footerUp;
      if (up) above = underHeadings();
    } else if (props.minRoomBelow === undefined) {
      up = !props.anchored && below < roomBelow && box.top > below;
    } else {
      up = !props.anchored && below < props.minRoomBelow;
      if (up) {
        above = underHeadings();
        up = above > below - 12;
      }
    }
    const room = up ? above : below - 12;
    setPlace({
      "--dropdown-left": `${String(box.left)}px`,
      "--dropdown-width": `${String(box.width)}px`,
      "--dropdown-top": up ? "auto" : `${String(box.bottom + 4)}px`,
      "--dropdown-bottom": up
        ? `${String(window.innerHeight - box.top + 4)}px`
        : "auto",
      "--dropdown-room": `${String(room)}px`,
      // With less room than one row, a list would show a strip of it.
      "--dropdown-shown":
        up && props.footer && room < leastHigh() ? "hidden" : "visible",
    });
  };

  const rowAt = (index: number) =>
    list?.querySelector<HTMLElement>(`#${CSS.escape(optionId(index))}`);

  const middle = (row: Element) => {
    const box = row.getBoundingClientRect();
    return box.top + box.height / 2;
  };

  /**
   * A list that ends after a whole row is not seen to go on, so one with rows
   * below is shortened to the middle of a row.
   */
  const cut = () => {
    if (!list || !props.cutRow) return;
    // The rows are measured without the limit, from the list's first one.
    const scrolled = list.scrollTop;
    list.style.maxBlockSize = "";
    list.scrollTop = 0;
    const box = list.getBoundingClientRect();
    const rows = [...list.querySelectorAll('[role="option"]')].map(
      (row) => middle(row) - box.top,
    );
    // A list that shows half of its last row or more is left whole.
    if ((rows.at(-1) ?? 0) > box.height) {
      // The first row is never the one cut: a list shows at least one whole.
      const end = rows
        .slice(1)
        .filter((row) => row < box.height)
        .at(-1);
      if (end !== undefined) list.style.maxBlockSize = `${String(end)}px`;
    }
    list.scrollTop = scrolled;
  };

  const reveal = (index: number) => {
    const option = rowAt(index);
    if (!list || !option) return;
    // Revealing a row must leave the form and its scroll containers in place.
    const top = list.getBoundingClientRect().top + list.clientTop;
    const bottom = top + list.clientHeight;
    const row = option.getBoundingClientRect();
    // An option brings the heading of its group, which may be a warning, where
    // both have room.
    const group = option.closest(".dropdown-group")?.getBoundingClientRect();
    const start =
      group && row.bottom - group.top <= list.clientHeight
        ? group.top
        : row.top;
    // Where the list cuts a row, the one after the revealed row shows its half.
    const after = props.cutRow ? rowAt(index + 1) : undefined;
    const half = after ? middle(after) : row.bottom;
    const end = half - start <= list.clientHeight ? half : row.bottom;
    if (start < top) list.scrollTop += start - top;
    else if (end > bottom) list.scrollTop += end - bottom;
  };
  // The rows that stand whole in a list that cuts a row, with their place in it.
  let seen = new Map<string, number>();
  // Read from the page alone: it is also taken before new rows are drawn.
  const look = () => {
    if (!list || !props.cutRow) return false;
    const box = list.getBoundingClientRect();
    let wholeRow = false;
    seen = new Map(
      [...list.querySelectorAll<HTMLElement>('[role="option"]')].flatMap(
        (option) => {
          const row = option.getBoundingClientRect();
          if (row.top >= box.top && row.bottom <= box.bottom) wholeRow = true;
          return row.top >= box.top - 1 && row.bottom <= box.bottom + 1
            ? [[option.dataset.value ?? "", row.top - box.top] as const]
            : [];
        },
      ),
    );
    return wholeRow;
  };

  // A searchable model list exposes the saved row even when it is unavailable.
  const openingRow = () => {
    const selected = selectedIndex();
    return props.search && visibleOptions()[selected]?.disabled
      ? selected
      : active();
  };

  /**
   * The rows or their room changed under an open list, and nobody asked for it:
   * what the person looks at stays where it was.
   */
  const refit = () => {
    if (!list || !props.cutRow) return;
    cut();
    for (const [value, top] of seen) {
      const at = visibleOptions().findIndex((option) => option.value === value);
      const row = rowAt(at)?.getBoundingClientRect();
      if (!row) continue;
      // Some engines quantize scrollTop. Restore the same visible pixel
      // even when the new row has a different fractional offset.
      const currentTop = row.top - list.getBoundingClientRect().top;
      list.scrollTop += props.search
        ? Math.round(currentTop) - Math.round(top)
        : currentTop - top;
      break;
    }
    // Keep a previously visible selection in view when its model becomes unavailable.
    const selected = selectedIndex();
    const saved = visibleOptions()[selected];
    const unavailable =
      props.search && saved?.disabled && seen.has(saved.value)
        ? saved.value
        : undefined;
    // The marked row is brought back only if the change took it out of sight.
    const marked = visibleOptions()[active()]?.value;
    const whole = marked !== undefined && seen.has(marked);
    let wholeRow = look();
    if (unavailable !== undefined && !seen.has(unavailable)) {
      reveal(selected);
      wholeRow = look();
    } else if (whole && !seen.has(marked)) {
      reveal(active());
      wholeRow = look();
    }
    if (footerUp && props.footer) {
      // An old scroll position can leave only partial rows when the menu
      // comes back under a heading. Bring back a row before showing it.
      if (!wholeRow && visibleOptions().length) {
        reveal(openingRow());
        wholeRow = look();
      }
      setShowsWholeRow(wholeRow || !visibleOptions().length);
    }
  };
  const moveTo = (index: number) => {
    setActive(index);
    reveal(index);
  };

  const show = (at = selectedIndex(), fromKeyboard = false) => {
    if (props.disabled || props.busy || open()) return;
    focusSearch = fromKeyboard && !!props.search;
    setActive(usable(at) ? at : first());
    seen = new Map();
    setShowsWholeRow(true);
    if (props.search) setPlace({});
    if (root) setClosedHeight(root.getBoundingClientRect().height);
    setOpen(true);
    props.onOpen?.();
  };

  createEffect(open, (shown) => {
    if (!shown || !root || !button || !popup) return;
    // Measure the trigger after opening has reflowed the form.
    const { up, short } = measureFooterMenu();
    footerUp = up;
    if (
      !footerUp &&
      (props.footer || props.anchored) &&
      window.innerHeight - button.getBoundingClientRect().bottom < roomBelow
    ) {
      button.scrollIntoView({ block: "center", inline: "nearest" });
    }
    position();
    const revealFrame = requestAnimationFrame(() => {
      // A short list that had to open above keeps its field under the pointer.
      // Longer lists still bring their footer into view.
      if (focusSearch) searchInput?.focus({ preventScroll: true });
      if (up && !short)
        popup?.scrollIntoView({ block: "nearest", inline: "nearest" });
      cut();
      reveal(openingRow());
      look();
    });
    let positionFrame: number | undefined;
    const schedulePosition = () => {
      if (positionFrame !== undefined) return;
      positionFrame = requestAnimationFrame(() => {
        positionFrame = undefined;
        position();
      });
    };
    const observer = new ResizeObserver(schedulePosition);
    observer.observe(root);
    observer.observe(button);
    observer.observe(popup);
    // A footer that grows takes its room from the list alone.
    if (list && props.cutRow) observer.observe(list);
    // Font swaps can also move the field without resizing it.
    document.fonts.addEventListener("loadingdone", schedulePosition);
    const follow = (event: Event) => {
      if (event.target instanceof Node && popup?.contains(event.target)) return;
      schedulePosition();
    };
    window.addEventListener("resize", schedulePosition);
    window.addEventListener("scroll", follow, true);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(revealFrame);
      if (positionFrame !== undefined) cancelAnimationFrame(positionFrame);
      document.fonts.removeEventListener("loadingdone", schedulePosition);
      window.removeEventListener("resize", schedulePosition);
      window.removeEventListener("scroll", follow, true);
    };
  });
  // The rows and the room for them can change while the list is open.
  createEffect(
    (before?: readonly [boolean, unknown, unknown]) => {
      const now = [open(), place(), groups()] as const;
      // New rows are not drawn yet: the old ones still say where the person is.
      if (before?.[0] && before[2] !== now[2]) look();
      return now;
    },
    ([shown]) => {
      // In the same turn: a scroll the new rows made is heard after this.
      if (shown) refit();
    },
  );
  const close = (focus = true) => {
    if (!open()) return;
    setOpen(false);
    props.onClose?.();
    setSearch("");
    if (focus) button?.focus();
  };
  onCleanup(() => {
    if (open()) props.onClose?.();
  });
  // By value: the rows can have moved since the press or the key that named one.
  const choose = (named: T | undefined) => {
    const option = visibleOptions().find((each) => each.value === named);
    if (!option || option.disabled || props.busy) return;
    close();
    if (option.value === props.value) return;
    setChosen({ value: option.value });
    props.onChange(option.value);
  };
  const chooseActive = () => choose(visibleOptions()[active()]?.value);

  /** Typing a label's start moves to it, as in a native select. */
  const typeahead = (key: string) => {
    const now = Date.now();
    typed = now - typedAt > 700 ? key : typed + key;
    typedAt = now;
    const needle = typed.toLocaleLowerCase(strings.locale);
    const count = visibleOptions().length;
    const start = open() ? active() : selectedIndex();
    for (let offset = typed.length > 1 ? 0 : 1; offset <= count; offset++) {
      const index = (start + offset) % count;
      const option = visibleOptions()[index];
      if (
        option &&
        !option.disabled &&
        option.label.toLocaleLowerCase(strings.locale).startsWith(needle)
      )
        return index;
    }
    return null;
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const key = event.key;
    if (!open()) {
      if (
        key === "ArrowDown" ||
        key === "ArrowUp" ||
        key === "Enter" ||
        key === " "
      ) {
        event.preventDefault();
        show(selectedIndex(), true);
      } else if (key === "Home" || key === "End") {
        event.preventDefault();
        show(key === "Home" ? first() : last(), true);
      } else if (
        key.length === 1 &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey
      ) {
        if (props.search && !props.disabled && !props.busy) {
          event.preventDefault();
          setSearch(key);
          show(first(), true);
          return;
        }
        // The list opens on the match and nothing is chosen yet, so a screen
        // reader user hears the option first and Escape keeps the value
        // (the W3C select-only combobox pattern).
        const found = typeahead(key);
        if (found !== null) {
          event.preventDefault();
          show(found, true);
        }
      }
      return;
    }
    // A row nobody sees is not marked or chosen: the keys bring the field and
    // its list back, and Tab leaves without a choice.
    if (
      menuHidden() &&
      // A shortcut of the browser or the app is not the list's.
      !(key.length === 1 && (event.ctrlKey || event.metaKey || event.altKey)) &&
      /^(Arrow(Up|Down)|Page(Up|Down)|Home|End|Enter|Tab|.)$/.test(key)
    ) {
      if (key === "Tab") close(false);
      else {
        event.preventDefault();
        button?.scrollIntoView({ block: "center", inline: "nearest" });
      }
      return;
    }
    switch (key) {
      case "ArrowDown":
        event.preventDefault();
        if (event.altKey) chooseActive();
        else moveTo(step(active(), 1));
        return;
      case "ArrowUp":
        event.preventDefault();
        if (event.altKey) chooseActive();
        else moveTo(step(active(), -1));
        return;
      case "Home":
        event.preventDefault();
        moveTo(first());
        return;
      case "End":
        event.preventDefault();
        moveTo(last());
        return;
      case "PageDown":
        event.preventDefault();
        moveTo(Math.min(last(), active() + 10));
        return;
      case "PageUp":
        event.preventDefault();
        moveTo(Math.max(first(), active() - 10));
        return;
      case "Enter":
        event.preventDefault();
        if (selectedIndex() >= 0 || !event.repeat) chooseActive();
        return;
      case " ":
        event.preventDefault();
        if (Date.now() - typedAt < 700) {
          const found = typeahead(key);
          if (found !== null) moveTo(found);
        } else chooseActive();
        return;
      case "Escape":
        event.preventDefault();
        event.stopPropagation();
        close();
        return;
      case "Tab":
        if (props.search) {
          if (!event.shiftKey && searchInput) {
            event.preventDefault();
            searchInput.focus({ preventScroll: true });
          } else close(false);
        } else chooseActive();
        return;
      default:
        if (
          key.length === 1 &&
          !event.ctrlKey &&
          !event.metaKey &&
          !event.altKey
        ) {
          const found = typeahead(key);
          if (found !== null) {
            event.preventDefault();
            moveTo(found);
          }
        }
    }
  };

  onSettled(() => {
    const outside = (event: PointerEvent) => {
      // Before the row's own handler, which records the new press.
      if (event.isPrimary) press = undefined;
      if (open() && root && !root.contains(event.target as Node)) close(false);
    };
    const cancelled = () => (press = undefined);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("pointercancel", cancelled, true);
    onCleanup(() => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("pointercancel", cancelled, true);
    });
  });

  const OptionList = () => (
    <div
      id={listId}
      ref={(element) => (list = element)}
      class="dropdown-list"
      hidden={!open()}
      role="listbox"
      aria-label={props.label}
      tabindex="-1"
      onScroll={look}
    >
      <For
        each={probe.lazyOptions && !open() ? [] : groups()}
        keyed={(group) => group.key}
      >
        {(group) => {
          const items = (
            <For each={group().options} keyed={(entry) => entry.option.value}>
              {(entry) => {
                const option = () => entry().option;
                const index = () => entry().index;
                return timed("options", () => (
                  <div
                    id={optionId(index())}
                    data-value={option().value}
                    class="dropdown-option"
                    role="option"
                    title={option().title ?? option().description}
                    aria-label={
                      describesWithHint(option()) ||
                      (props.describeHints && option().hint)
                        ? option().label
                        : undefined
                    }
                    aria-describedby={
                      describesWithHint(option()) ||
                      (props.describeHints && option().hint)
                        ? hintId(index())
                        : undefined
                    }
                    aria-description={
                      describesWithHint(option())
                        ? undefined
                        : option().description
                    }
                    aria-selected={
                      index() === selectedIndex() ? "true" : "false"
                    }
                    aria-disabled={option().disabled ? "true" : undefined}
                    data-active={
                      open() && index() === active() ? "" : undefined
                    }
                    lang={option().lang}
                    onPointerMove={() => {
                      if (pointerMoved() && !option().disabled)
                        setActive(index());
                    }}
                    onPointerDown={(event) => {
                      if (event.isPrimary && event.button === 0)
                        press = option().value;
                    }}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={(event) => {
                      const own = option().value;
                      // A pointer's own click chooses no other row than the one
                      // it came down on. A click that the page sends
                      // (moved-press.ts), or one without a pointer, names its row.
                      if (
                        event.isTrusted &&
                        event.detail &&
                        press !== undefined &&
                        press !== own
                      )
                        return;
                      press = undefined;
                      choose(own);
                    }}
                  >
                    <Show when={option().icon}>
                      {(icon) => <span class="dropdown-icon">{icon()()}</span>}
                    </Show>
                    <span class="dropdown-option-text">
                      <span
                        class="dropdown-option-label"
                        title={option().description}
                        style={{ "font-family": labelFont(option()) }}
                      >
                        {props.renderLabel?.(option(), "row") ?? option().label}
                      </span>
                      <Show when={option().hint}>
                        {(hint) => (
                          <span
                            id={
                              describesWithHint(option()) || props.describeHints
                                ? hintId(index())
                                : undefined
                            }
                            class="dropdown-option-hint"
                          >
                            {hint()}
                          </span>
                        )}
                      </Show>
                    </span>
                    <span class="dropdown-check" aria-hidden="true" />
                  </div>
                ));
              }}
            </For>
          );
          return (
            <Show when={group().label} fallback={items}>
              {(label) => {
                const heading = createUniqueId();
                return (
                  <div
                    class="dropdown-group"
                    role="group"
                    aria-labelledby={heading}
                  >
                    <p
                      id={heading}
                      class="dropdown-group-label"
                      data-repeated={
                        group().options.every(({ option }) =>
                          option.label.startsWith(label()),
                        )
                          ? ""
                          : undefined
                      }
                      role="presentation"
                    >
                      {label()}
                    </p>
                    <Show when={group().options[0]?.option.groupHint}>
                      {(hint) => <p class="dropdown-group-hint">{hint()}</p>}
                    </Show>
                    {items}
                  </div>
                );
              }}
            </Show>
          );
        }}
      </For>
      {props.tail?.()}
    </div>
  );

  return (
    <div
      class={[
        "dropdown",
        props.class,
        props.showSelectedDescription && "dropdown-with-description",
      ]}
      ref={(element) => (root = element)}
      data-open={open() ? "" : undefined}
      data-searchable={props.search ? "" : undefined}
      data-has-footer={props.footer ? "" : undefined}
      data-up={open() && place()["--dropdown-top"] === "auto" ? "" : undefined}
      // The footer stands under the closed field and leaves it for the open
      // list. A press elsewhere closes the list at its pointer-down, and what
      // it presses must not move before its pointer-up.
      style={{
        "min-block-size":
          open() && props.footer ? `${String(closedHeight())}px` : undefined,
      }}
      onKeyDown={(event) => {
        if (
          !(props.footer || props.note || props.search) ||
          !open() ||
          event.key !== "Escape"
        )
          return;
        event.preventDefault();
        event.stopPropagation();
        close();
      }}
      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (!(next instanceof Node) || !root?.contains(next)) close(false);
      }}
      data-anchored={props.anchored ? "" : undefined}
    >
      <button
        type="button"
        id={buttonId()}
        ref={(element) => (button = element)}
        class="dropdown-button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={listId}
        aria-labelledby={props.labelledBy}
        aria-label={props.labelledBy ? undefined : props.label}
        aria-describedby={describedBy()}
        aria-invalid={props.invalid ? "true" : undefined}
        title={controlDescription()}
        aria-activedescendant={
          open() && active() >= 0 ? optionId(active()) : undefined
        }
        disabled={props.disabled}
        aria-disabled={props.busy ? "true" : undefined}
        onClick={() => (open() ? close() : show())}
        onKeyDown={onKeyDown}
      >
        <Show when={selected()?.icon}>
          {(icon) => <span class="dropdown-icon">{icon()()}</span>}
        </Show>
        <span
          id={emptyLabel() ? descriptionId : undefined}
          class={["dropdown-value", emptyLabel() && "muted"]}
          title={props.fullValueTitle ? selected()?.label : undefined}
          lang={selected()?.lang}
          style={{ "font-family": labelFont(selected()) }}
        >
          <Show
            when={props.renderLabel && selected()}
            keyed
            fallback={selected()?.label ?? emptyLabel() ?? ""}
          >
            {(option) => props.renderLabel?.(option, "field") ?? option.label}
          </Show>
        </span>
        <ChevronDown />
      </button>
      <Saving now={!!props.saving && chosen() !== undefined} />
      <Show when={description()}>
        {(value) => (
          <span
            id={descriptionId}
            class="dropdown-selected-description"
            hidden={!props.showSelectedDescription || !selected()?.value}
          >
            {value()}
          </span>
        )}
      </Show>
      <Show when={props.name}>
        {(name) => <input type="hidden" name={name()} value={props.value} />}
      </Show>
      {/* The phone sheet's dimmed page: a press on it closes the sheet. */}
      <div
        class="dropdown-backdrop"
        hidden={!open()}
        aria-hidden="true"
        onMouseDown={(event) => event.preventDefault()}
        onClick={(event) => {
          // A tap whose row left its place can land here, and chooses nothing.
          if (event.detail && press !== undefined) return;
          close();
        }}
      />
      <div
        class="dropdown-popup"
        ref={(element) => (popup = element)}
        hidden={!open() && !props.footer}
        style={{
          ...place(),
          "--dropdown-shown": menuHidden() ? "hidden" : "visible",
        }}
      >
        <p class="dropdown-sheet-title" aria-hidden="true">
          {props.label}
        </p>
        <Show when={props.search} fallback={<OptionList />}>
          {(labels) => (
            <div
              class="dropdown-menu"
              ref={(element) => (menu = element)}
              hidden={!open()}
            >
              <div class="dropdown-search-bar">
                <input
                  ref={(element) => (searchInput = element)}
                  class="dropdown-search"
                  type="text"
                  role="combobox"
                  aria-label={labels().label}
                  aria-autocomplete="list"
                  aria-controls={listId}
                  aria-expanded={open() ? "true" : "false"}
                  aria-activedescendant={
                    open() && active() >= 0 ? optionId(active()) : undefined
                  }
                  placeholder={labels().label}
                  autocomplete="off"
                  spellcheck={false}
                  value={search()}
                  onInput={(event) => {
                    setSearch(event.currentTarget.value);
                    setActiveValue(undefined);
                    if (list) list.scrollTop = 0;
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Tab") return;
                    if (
                      !search() &&
                      (event.key === "Home" || event.key === "End")
                    ) {
                      onKeyDown(event);
                      return;
                    }
                    if (
                      /^(Arrow(Up|Down)|Enter|Escape|Page(Up|Down))$/.test(
                        event.key,
                      )
                    )
                      onKeyDown(event);
                  }}
                />
                {labels().action?.()}
              </div>
              <Show when={visibleOptions().length === 0}>
                <p class="dropdown-search-empty" role="status">
                  {labels().empty}
                </p>
              </Show>
              <OptionList />
            </div>
          )}
        </Show>
        {props.footer?.()}
        <Show when={open()}>{props.note?.()}</Show>
      </div>
    </div>
  );
}
