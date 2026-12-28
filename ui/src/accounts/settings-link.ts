import { settingsHref } from "../shell/section-list";

export function accountSettingsId(accountId: string) {
  return `account-${accountId}`;
}

export function accountKeySettingsHref(accountId: string) {
  return `${settingsHref("accounts")}#${accountSettingsId(accountId)}`;
}
