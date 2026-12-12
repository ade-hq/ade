//! macOS user locale for the UTF-8 fallback (contract 5.4).

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::string::{CFString, CFStringRef};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFLocaleCopyCurrent() -> CFTypeRef;
    fn CFLocaleGetValue(locale: CFTypeRef, key: CFStringRef) -> CFTypeRef;
    static kCFLocaleLanguageCode: CFStringRef;
    static kCFLocaleCountryCode: CFStringRef;
}

pub(super) fn utf8_locale() -> String {
    current_language_and_region()
        .map(|(language, region)| format!("{language}_{region}.UTF-8"))
        .unwrap_or_else(|| "en_US.UTF-8".into())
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
