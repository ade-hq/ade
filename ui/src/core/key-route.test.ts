import { afterEach, expect, test } from "vitest";
import { language, setLanguage } from "../strings";
import { reasonText } from "./errors";

const previousLanguage = language();
afterEach(() => setLanguage(previousLanguage));

test("a key route refusal names only the supplied host and vendor", () => {
  const details = {
    reason: "key_route",
    path: "settings.local.json",
    host: "elsewhere.invalid",
    vendor: "Anthropic",
  };

  setLanguage("en");
  expect(reasonText("account_unusable", details)).toBe(
    "settings.local.json sets another service address: elsewhere.invalid. The key would go there and not to Anthropic, so the agent was not started. Remove that address or choose another account.",
  );
  setLanguage("ru");
  expect(reasonText("account_unusable", details)).toBe(
    "В settings.local.json указан другой адрес сервиса: elsewhere.invalid. Ключ ушёл бы туда, а не в Anthropic, поэтому агент не запущен. Уберите этот адрес или выберите другой аккаунт.",
  );
});

test("a key route refusal with no readable host names the settings and vendor", () => {
  const details = {
    reason: "key_route",
    path: "config.toml",
    vendor: "OpenAI",
  };

  setLanguage("en");
  expect(reasonText("account_unusable", details)).toBe(
    "Because of the settings in config.toml the key could go somewhere other than OpenAI, so the agent was not started. Remove them or choose another account.",
  );
  setLanguage("ru");
  expect(reasonText("account_unusable", details)).toBe(
    "Из-за настроек в config.toml ключ может уйти не в OpenAI, поэтому агент не запущен. Уберите их или выберите другой аккаунт.",
  );
});
