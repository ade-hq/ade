interface PluralForms {
  one: string;
  few: string;
  many: string;
  other: string;
}

/** Whole calendar days from `date` to `now`, by the local calendar. */
function daysBefore(date: Date, now: Date): number {
  const day = (value: Date) =>
    new Date(value.getFullYear(), value.getMonth(), value.getDate()).getTime();
  return Math.round((day(now) - day(date)) / 86_400_000);
}

export function createFormatters(locale: string, justNow: string) {
  const pluralRules = new Intl.PluralRules(locale);
  const numbers = new Intl.NumberFormat(locale);
  const compact = new Intl.NumberFormat(locale, { notation: "compact" });
  const percent = new Intl.NumberFormat(locale, {
    style: "percent",
    maximumFractionDigits: 0,
  });
  const gigabytes = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 });
  const gibibytes = (bytes: number) => gigabytes.format(bytes / 1024 ** 3);
  const dollars = new Intl.NumberFormat(locale, {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: 0,
  });
  const percentOf = (value: number) => percent.format(value / 100);

  const clock = new Intl.DateTimeFormat(locale, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });

  const dayClock = new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });

  /** «14:00» today, «12 дек., 14:00» on another day. */
  function moment(iso: string, now: Date = new Date()): string {
    const date = new Date(iso);
    return daysBefore(date, now) === 0
      ? clock.format(date)
      : dayClock.format(date);
  }

  // Times read the local clock; days and «ago» come from Intl, so the forms
  // («вчера», «3 дня назад», «5 мин. назад») follow the locale.
  const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  const relativeShort = new Intl.RelativeTimeFormat(locale, {
    numeric: "auto",
    style: "short",
  });

  function capitalized(text: string): string {
    return text.charAt(0).toLocaleUpperCase(locale) + text.slice(1);
  }

  /** «только что», «5 мин. назад», «2 ч. назад», «вчера», «3 дня назад». */
  function ago(minutes: number): string {
    if (minutes < 1) return justNow;
    if (minutes < 60) return relativeShort.format(-minutes, "minute");
    if (minutes < 24 * 60)
      return relativeShort.format(-Math.floor(minutes / 60), "hour");
    return relative.format(-Math.floor(minutes / (24 * 60)), "day");
  }

  /** «Сегодня, 14:20», «Вчера, 11:05», «3 дня назад, 07:03». */
  function when(iso: string, now: Date = new Date()): string {
    const date = new Date(iso);
    return `${capitalized(relative.format(-daysBefore(date, now), "day"))}, ${clock.format(date)}`;
  }

  function counted(count: number, forms: PluralForms): string {
    const category = pluralRules.select(count);
    const form =
      category === "one" || category === "few" || category === "many"
        ? forms[category]
        : forms.other;
    return `${numbers.format(count)} ${form}`;
  }

  return {
    pluralRules,
    numbers,
    compact,
    percent,
    gigabytes,
    gibibytes,
    dollars,
    percentOf,
    clock,
    moment,
    ago,
    when,
    counted,
  };
}
