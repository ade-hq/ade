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
  /**
   * Every percentage on a screen: «50 %» with a no-break space, "50%". A
   * whole number unless `digits` says otherwise.
   */
  const percentOf = (
    value: number,
    digits?: Pick<
      Intl.NumberFormatOptions,
      | "minimumFractionDigits"
      | "maximumFractionDigits"
      | "maximumSignificantDigits"
    >,
  ) =>
    (digits
      ? new Intl.NumberFormat(locale, { style: "percent", ...digits })
      : percent
    ).format(value / 100);
  const cents = new Intl.NumberFormat(locale, {
    style: "currency",
    currency: "USD",
  });

  /** An amount in millionths of a dollar: «0,66 $», «< 0,01 $» below a cent. */
  function money(micros: number): string {
    return micros > 0 && micros < 10_000
      ? `< ${cents.format(0.01)}`
      : cents.format(micros / 1_000_000);
  }

  const compactDollars = new Intl.NumberFormat(locale, {
    notation: "compact",
    style: "currency",
    currency: "USD",
    maximumSignificantDigits: 3,
  });

  /**
   * An amount where a row has little room: «0,66 $», «1,23 тыс. $» from a
   * thousand. The long ones round down, so «≥» stays true.
   */
  function moneyShort(micros: number): string {
    const amount = micros / 1_000_000;
    if (amount < 1_000) return money(micros);
    const step = 10 ** (Math.floor(Math.log10(amount)) - 2);
    return compactDollars.format(Math.floor(amount / step) * step);
  }

  /** A part of a whole; a trace of it is not «0%», nor almost all «100%». */
  function portion(part: number, whole: number): string {
    const share = whole > 0 ? part / whole : 0;
    if (share > 0 && share < 0.01) return `< ${percent.format(0.01)}`;
    if (share < 1 && share > 0.99) return `> ${percent.format(0.99)}`;
    return percent.format(share);
  }

  /** A date without a time, as the rate table keeps it: «1 дек. 2026 г.». */
  const calendar = new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "short",
    year: "numeric",
    timeZone: "UTC",
  });
  const calendarDay = (date: string) => calendar.format(new Date(date));

  const clock = new Intl.DateTimeFormat(locale, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });

  const dayClockOptions: Intl.DateTimeFormatOptions = {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  };
  const dayClock = new Intl.DateTimeFormat(locale, dayClockOptions);
  const longDayMonth = new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "long",
  });
  const longDate = (date: Date) => longDayMonth.format(date);
  const calendarClock = new Intl.DateTimeFormat(locale, {
    ...dayClockOptions,
    timeZone: "UTC",
  });

  /** A recorded calendar minute, or the calendar day when no time was saved. */
  function calendarMinute(value: string): string {
    return value.length === 10
      ? calendarDay(value)
      : calendarClock.format(new Date(`${value}Z`));
  }

  function isToday(iso: string, now: Date = new Date()): boolean {
    return daysBefore(new Date(iso), now) === 0;
  }

  const datedMoment = (iso: string) => wholeDay(dayClock.format(new Date(iso)));

  /** «14:00» today, «12 дек., 14:00» on another day. */
  function moment(iso: string, now: Date = new Date()): string {
    const date = new Date(iso);
    return isToday(iso, now) ? clock.format(date) : dayClock.format(date);
  }

  /** The time today, with the full day and month for a different date. */
  function longMoment(iso: string, now: Date = new Date()): string {
    const date = new Date(iso);
    const time = clock.format(date);
    return isToday(iso, now) ? time : `${longDate(date)}, ${time}`;
  }

  /** A `moment` whose day and month stay on one line. */
  function wholeDay(moment: string): string {
    return moment.replace(" ", "\u00a0");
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
    gigabytes,
    gibibytes,
    dollars,
    percentOf,
    money,
    moneyShort,
    portion,
    calendarDay,
    calendarMinute,
    clock,
    isToday,
    moment,
    datedMoment,
    longMoment,
    longDate,
    wholeDay,
    ago,
    when,
    counted,
    capitalized,
  };
}
