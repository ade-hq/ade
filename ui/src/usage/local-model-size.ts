import type { Language } from "../strings";

const units = {
  en: ["B", "KB", "MB", "GB"],
  ru: ["Б", "КБ", "МБ", "ГБ"],
} as const;
const number = {
  en: new Intl.NumberFormat("en", { maximumFractionDigits: 1 }),
  ru: new Intl.NumberFormat("ru", { maximumFractionDigits: 1 }),
};

export function formatDecimalSize(bytes: number, language: Language) {
  const unit = bytes >= 1e9 ? 3 : bytes >= 1e6 ? 2 : bytes >= 1e3 ? 1 : 0;
  return `${number[language].format(bytes / 1000 ** unit)}\u00a0${units[language][unit]}`;
}

export function formatVramSize(
  bytes: number,
  language: Language,
  minimumFractionDigits = 0,
) {
  const gib = bytes / 1024 ** 3;
  const amount = gib.toLocaleString(language, {
    minimumFractionDigits,
    maximumFractionDigits: 1,
  });
  return `${amount}\u00a0${units[language][3]}`;
}
