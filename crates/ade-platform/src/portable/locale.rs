//! The interface language's locale from the environment (ADE-19): gettext's order on a Unix
//! desktop, as a BCP 47 tag for the web page. Linux reads it (`desktop.rs`); the rule itself has
//! no `cfg`, so its tests run everywhere.

/// The messages locale as a BCP 47 tag (`ru-RU`), chosen as gettext chooses it: `LC_ALL`, then
/// `LC_MESSAGES`, then `LANG`, with the first entry of `LANGUAGE` ahead of them unless the locale
/// is C. `None` when it is C, POSIX or unset.
pub fn messages_locale(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    let locale = set("LC_ALL")
        .or_else(|| set("LC_MESSAGES"))
        .or_else(|| set("LANG"))?;
    let tag = language_tag(&locale)?;
    let preferred = set("LANGUAGE").and_then(|list| list.split(':').find_map(language_tag));
    Some(preferred.unwrap_or(tag))
}

/// `ru_RU.UTF-8@euro` becomes `ru-RU`; C and POSIX name no language.
fn language_tag(locale: &str) -> Option<String> {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    if name.is_empty() || name == "C" || name == "POSIX" {
        return None;
    }
    Some(name.replace('_', "-"))
}

#[cfg(test)]
mod tests {
    use super::messages_locale;

    fn locale(vars: &[(&str, &str)]) -> Option<String> {
        messages_locale(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn lang_names_the_locale() {
        assert_eq!(locale(&[("LANG", "ru_RU.UTF-8")]).as_deref(), Some("ru-RU"));
        assert_eq!(locale(&[("LANG", "th_TH.UTF-8")]).as_deref(), Some("th-TH"));
        assert_eq!(locale(&[("LANG", "de_DE@euro")]).as_deref(), Some("de-DE"));
    }

    #[test]
    fn messages_categories_come_before_lang() {
        let vars = [("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "ru_RU.UTF-8")];
        assert_eq!(locale(&vars).as_deref(), Some("ru-RU"));
        let vars = [("LC_ALL", "en_GB.UTF-8"), ("LC_MESSAGES", "ru_RU.UTF-8")];
        assert_eq!(locale(&vars).as_deref(), Some("en-GB"));
    }

    #[test]
    fn language_leads_unless_the_locale_is_c() {
        // Plasma keeps formats in LANG and the interface language in LANGUAGE.
        let vars = [("LANG", "en_US.UTF-8"), ("LANGUAGE", "ru:en_US")];
        assert_eq!(locale(&vars).as_deref(), Some("ru"));
        assert_eq!(locale(&[("LANG", "C"), ("LANGUAGE", "ru")]), None);
    }

    #[test]
    fn c_posix_and_nothing_name_no_language() {
        assert_eq!(locale(&[("LANG", "C.UTF-8")]), None);
        assert_eq!(
            locale(&[("LC_ALL", "POSIX"), ("LANG", "ru_RU.UTF-8")]),
            None
        );
        assert_eq!(locale(&[("LANG", "")]), None);
        assert_eq!(locale(&[]), None);
    }
}
