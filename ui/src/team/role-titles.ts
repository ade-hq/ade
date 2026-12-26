import aliases from "./role-titles.json" with { type: "json" };

const titles = new Map(Object.entries(aliases));
const formerTitles = new Map<string, string[]>();
for (const [former, shown] of titles) {
  const names = formerTitles.get(shown) ?? [];
  names.push(former);
  formerTitles.set(shown, names);
}

/** The core assigns this display name only to a role that predates the migration. */
export function shownRoleTitle(role: {
  title: string;
  legacy_title?: string;
}): string {
  return role.legacy_title ?? role.title;
}

export function roleTitleSearchTerms(
  title: string,
  savedTitle = title,
): readonly string[] {
  return [title, savedTitle, ...(formerTitles.get(title) ?? [])];
}
