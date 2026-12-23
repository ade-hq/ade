//! macOS user locale for the UTF-8 fallback (contract 5.4).

use std::ffi::CString;
use std::ptr;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::string::{CFString, CFStringRef};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFLocaleCopyCurrent() -> CFTypeRef;
    fn CFLocaleCopyPreferredLanguages() -> CFArrayRef;
    fn CFLocaleGetValue(locale: CFTypeRef, key: CFStringRef) -> CFTypeRef;
    static kCFLocaleLanguageCode: CFStringRef;
    static kCFLocaleCountryCode: CFStringRef;
}

const DEFAULT_UTF8_LOCALE: &str = "en_US.UTF-8";

pub(super) fn utf8_locale() -> String {
    current_language_and_region()
        .map(|(language, region)| utf8_locale_for(&language, &region))
        .unwrap_or_else(|| DEFAULT_UTF8_LOCALE.into())
}

fn utf8_locale_for(language: &str, region: &str) -> String {
    let candidate = format!("{language}_{region}.UTF-8");
    let Ok(name) = CString::new(candidate.as_str()) else {
        return DEFAULT_UTF8_LOCALE.into();
    };
    // SAFETY: name is NUL-terminated and a null base is accepted. The new locale
    // is independent of the active locale and is released once if creation succeeds.
    unsafe {
        let locale = libc::newlocale(libc::LC_CTYPE_MASK, name.as_ptr(), ptr::null_mut());
        if locale.is_null() {
            return DEFAULT_UTF8_LOCALE.into();
        }
        libc::freelocale(locale);
    }
    candidate
}

fn current_language_and_region() -> Option<(String, String)> {
    // SAFETY: the Copy rule transfers ownership of a non-null locale; both keys
    // name string properties and live for the life of CoreFoundation.
    unsafe {
        let locale = CFLocaleCopyCurrent();
        if locale.is_null() {
            return None;
        }
        let locale = CFType::wrap_under_create_rule(locale);
        let value = |key| {
            let raw = CFLocaleGetValue(locale.as_CFTypeRef(), key);
            if raw.is_null() {
                return None;
            }
            CFType::wrap_under_get_rule(raw)
                .downcast_into::<CFString>()
                .map(|value| value.to_string())
                .filter(|value| !value.is_empty())
        };
        Some((value(kCFLocaleLanguageCode)?, value(kCFLocaleCountryCode)?))
    }
}

/// The first of the languages chosen in System Settings, as a BCP 47 tag.
pub(crate) fn preferred_language() -> Option<String> {
    // SAFETY: the Copy rule transfers ownership of a non-null array of CFString.
    let languages = unsafe {
        let languages = CFLocaleCopyPreferredLanguages();
        if languages.is_null() {
            return None;
        }
        CFArray::<CFString>::wrap_under_create_rule(languages)
    };
    languages.get(0).map(|language| language.to_string())
}

#[cfg(test)]
mod tests {
    use super::utf8_locale_for;

    #[test]
    fn utf8_locale_falls_back_for_unsupported_pairs() {
        assert_eq!(utf8_locale_for("en", "RU"), "en_US.UTF-8");
        assert_eq!(utf8_locale_for("en", "DE"), "en_US.UTF-8");
        assert_eq!(utf8_locale_for("es", "419"), "en_US.UTF-8");
    }

    #[test]
    fn utf8_locale_keeps_supported_pair() {
        assert_eq!(utf8_locale_for("ru", "RU"), "ru_RU.UTF-8");
    }
}
