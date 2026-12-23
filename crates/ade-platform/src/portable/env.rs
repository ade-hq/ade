//! Environment names (contract 1.3, 5.3): an ordered map whose name comparison follows one of two
//! rules, and ADE's reserved prefix. No `cfg` here, so the Windows rule is unit-tested on Linux.

use std::ffi::{OsStr, OsString};

/// How two environment names compare.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameRule {
    /// Linux and macOS: byte for byte.
    CaseSensitive,
    /// Windows: ignoring letter case. Valid UTF-8 names compare character by character after a
    /// one-to-one upper-case mapping (a character whose upper case is longer stays as it is), which
    /// approximates the table Windows folds names with; anything else by ASCII case.
    CaseInsensitive,
}

impl NameRule {
    pub fn same(self, a: &OsStr, b: &OsStr) -> bool {
        match self {
            NameRule::CaseSensitive => a == b,
            NameRule::CaseInsensitive => match (a.to_str(), b.to_str()) {
                (Some(a), Some(b)) => a.chars().map(simple_upper).eq(b.chars().map(simple_upper)),
                _ => a
                    .as_encoded_bytes()
                    .eq_ignore_ascii_case(b.as_encoded_bytes()),
            },
        }
    }
}

fn simple_upper(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// An ordered map of names to values under one `NameRule`.
#[derive(Clone, Debug)]
pub struct OrderedEnv {
    rule: NameRule,
    vars: Vec<(OsString, OsString)>,
}

impl OrderedEnv {
    pub fn new(rule: NameRule) -> Self {
        OrderedEnv {
            rule,
            vars: Vec::new(),
        }
    }

    pub fn rule(&self) -> NameRule {
        self.rule
    }

    fn position(&self, name: &OsStr) -> Option<usize> {
        self.vars
            .iter()
            .position(|(existing, _)| self.rule.same(existing, name))
    }

    pub fn get(&self, name: &OsStr) -> Option<&OsStr> {
        self.position(name).map(|i| self.vars[i].1.as_os_str())
    }

    /// Replaces an existing name that is equal under the rule, in place; the new spelling wins.
    pub fn set(&mut self, name: OsString, value: OsString) {
        match self.position(&name) {
            Some(i) => self.vars[i] = (name, value),
            None => self.vars.push((name, value)),
        }
    }

    pub fn remove(&mut self, name: &OsStr) {
        let rule = self.rule;
        self.vars.retain(|(existing, _)| !rule.same(existing, name));
    }

    pub fn iter(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> {
        self.vars
            .iter()
            .map(|(name, value)| (name.as_os_str(), value.as_os_str()))
    }

    pub fn len(&self) -> usize {
        self.vars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }
}

/// The name and the value of one `NAME=value` entry of a Windows environment block. A name can begin
/// with `=`, as `=C:`, a drive's current folder, does.
pub fn split_entry(entry: &[u16]) -> Option<(&[u16], &[u16])> {
    let equals = u16::from(b'=');
    let at = 1 + entry.get(1..)?.iter().position(|unit| *unit == equals)?;
    Some((&entry[..at], &entry[at + 1..]))
}

/// ADE's reserved prefix, compared ignoring ASCII case on every OS.
pub const RESERVED_PREFIX: &str = "ADE_";

pub fn is_reserved(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    bytes.len() >= RESERVED_PREFIX.len()
        && bytes[..RESERVED_PREFIX.len()].eq_ignore_ascii_case(RESERVED_PREFIX.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(s: &str) -> &OsStr {
        OsStr::new(s)
    }

    #[test]
    fn reserved_on_every_rule() {
        for name in ["ADE_X", "ade_x", "Ade_x", "aDe_HOME", "ADE_"] {
            assert!(is_reserved(os(name)), "{name}");
        }
        for name in ["ADE", "ADEX", "XADE_", "", "AD", "PATH"] {
            assert!(!is_reserved(os(name)), "{name}");
        }
    }

    #[test]
    fn a_block_entry_splits_at_the_first_equals_sign_after_the_name() {
        let split = |entry: &str| {
            let units: Vec<u16> = entry.encode_utf16().collect();
            split_entry(&units).map(|(name, value)| {
                (
                    String::from_utf16(name).unwrap(),
                    String::from_utf16(value).unwrap(),
                )
            })
        };
        for (entry, name, value) in [
            ("Path=C:\\a;D:\\Папка", "Path", "C:\\a;D:\\Папка"),
            ("OPTS=--x=1", "OPTS", "--x=1"),
            ("EMPTY=", "EMPTY", ""),
            ("=C:=C:\\work", "=C:", "C:\\work"),
        ] {
            assert_eq!(split(entry), Some((name.into(), value.into())), "{entry}");
        }
        for entry in ["", "=", "NAME", "=C:"] {
            assert_eq!(split(entry), None, "{entry}");
        }
    }

    #[test]
    fn windows_rule_replaces_path_spelling() {
        let mut env = OrderedEnv::new(NameRule::CaseInsensitive);
        env.set("Path".into(), "a".into());
        env.set("HOME".into(), "h".into());
        env.set("PATH".into(), "b".into());
        assert_eq!(env.len(), 2);
        let names: Vec<_> = env.iter().map(|(n, _)| n.to_owned()).collect();
        assert_eq!(names, vec![OsString::from("PATH"), OsString::from("HOME")]);
        assert_eq!(env.get(os("path")), Some(os("b")));
        env.remove(os("pAtH"));
        assert_eq!(env.get(os("PATH")), None);
        assert_eq!(env.len(), 1);
    }

    #[test]
    fn unix_rule_keeps_both_spellings() {
        let mut env = OrderedEnv::new(NameRule::CaseSensitive);
        env.set("Path".into(), "a".into());
        env.set("PATH".into(), "b".into());
        assert_eq!(env.len(), 2);
        assert_eq!(env.get(os("Path")), Some(os("a")));
        assert_eq!(env.get(os("PATH")), Some(os("b")));
        assert_eq!(env.get(os("path")), None);
        env.remove(os("PATH"));
        assert_eq!(env.get(os("Path")), Some(os("a")));
    }

    #[test]
    fn insensitive_rule_folds_non_ascii() {
        assert!(NameRule::CaseInsensitive.same(os("straße_ä"), os("STRAßE_Ä")));
        assert!(!NameRule::CaseInsensitive.same(os("straße"), os("STRASSE")));
        assert!(NameRule::CaseInsensitive.same(os("ÿ"), os("Ÿ")));
        assert!(!NameRule::CaseSensitive.same(os("a"), os("A")));
    }

    #[test]
    fn order_is_kept() {
        let mut env = OrderedEnv::new(NameRule::CaseSensitive);
        for name in ["C", "A", "B"] {
            env.set(name.into(), "v".into());
        }
        env.set("A".into(), "w".into());
        let names: Vec<_> = env.iter().map(|(n, _)| n.to_str().unwrap()).collect();
        assert_eq!(names, ["C", "A", "B"]);
    }
}
