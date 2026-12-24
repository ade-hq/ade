// ADE-560: when adehq or the person tries an overloaded model again. A line has the bare time today
// and the day with it on another day, so the page's clock stands at `now` (in UTC) and the words
// expected of `next` are written here, beside the two instants they come from.
export const today = {
  now: new Date("2026-12-24T10:00:00.000Z"),
  next: "2026-12-24T10:25:00.000Z",
  ru: "в 10:25",
  en: "at 10:25",
};

/** Ten minutes before midnight. */
export const overMidnight: typeof today = {
  now: new Date("2026-12-24T23:50:00.000Z"),
  next: "2026-12-25T00:15:00.000Z",
  ru: "25 дек., 00:15",
  en: "Dec 25, 00:15",
};
