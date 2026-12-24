//! JSON with comments and trailing commas, as Rulesync's `.jsonc` files and Antigravity's
//! `mcp_config.json` are written. Serde still validates the result.

use serde_json::{Map, Value, json};

pub fn parse(bytes: &[u8]) -> Option<Value> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice(&normalize(bytes)?).ok()
}

/// The object in `text` with `members` after its own, which keep their order and their spelling.
/// A name that is there twice counts with its later value, in serde and in jsonc-parser alike.
pub(crate) fn append(text: &str, members: &Map<String, Value>) -> Option<String> {
    let mut first = parse(text.as_bytes())?.as_object()?.is_empty();
    let own = String::from_utf8(normalize(text.trim_start_matches('\u{feff}').as_bytes())?).ok()?;
    let mut text = own.trim_end().strip_suffix('}')?.to_owned();
    for (name, value) in members {
        if !std::mem::take(&mut first) {
            text.push(',');
        }
        text.push_str(&json!(name).to_string());
        text.push(':');
        text.push_str(&value.to_string());
    }
    text.push('}');
    Some(text)
}

/// Comments become white space and a comma before a closing bracket disappears, both outside
/// string literals. `None` for an unterminated string or comment.
fn normalize(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'"' => {
                out.push(byte);
                index += 1;
                loop {
                    let inner = *bytes.get(index)?;
                    out.push(inner);
                    index += 1;
                    match inner {
                        b'\\' => {
                            out.push(*bytes.get(index)?);
                            index += 1;
                        }
                        b'"' => break,
                        _ => {}
                    }
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while bytes.get(index).is_some_and(|&next| next != b'\n') {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                loop {
                    if bytes.get(index)? == &b'*' && bytes.get(index + 1) == Some(&b'/') {
                        index += 2;
                        break;
                    }
                    index += 1;
                }
                out.push(b' ');
            }
            b',' => {
                let mut ahead = index + 1;
                while bytes.get(ahead).is_some_and(u8::is_ascii_whitespace) {
                    ahead += 1;
                }
                // A comment between the comma and the bracket hides it from this look-ahead, so
                // the comma stays and serde refuses the file; that is the safe outcome.
                if !matches!(bytes.get(ahead), Some(b'}' | b']')) {
                    out.push(byte);
                }
                index += 1;
            }
            _ => {
                out.push(byte);
                index += 1;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{append, parse};

    #[test]
    fn reads_comments_and_trailing_commas() {
        let text = br#"{
          // a line comment
          "a": [1, 2, /* inline */ 3,],
          "url": "https://example.com//not-a-comment",
          "quote": "a \" // still a string",
        }"#;
        assert_eq!(
            parse(text),
            Some(json!({
                "a": [1, 2, 3],
                "url": "https://example.com//not-a-comment",
                "quote": "a \" // still a string"
            }))
        );
    }

    #[test]
    fn refuses_what_is_not_json() {
        assert_eq!(parse(b"{\"a\": /* open"), None);
        assert_eq!(parse(b"{\"a\": \"open"), None);
        assert_eq!(parse(b"{a: 1}"), None);
    }

    #[test]
    fn appends_members_after_the_objects_own() {
        let members = json!({"b": [2], "c": null});
        let members = members.as_object().unwrap();
        for (text, expected) in [
            ("{}", r#"{"b":[2],"c":null}"#),
            ("{ /* nothing */ }", r#"{"b":[2],"c":null}"#),
            (
                "\u{feff}{\"z\": 1, // the first\n\"a\": {},\n}\n",
                r#"{"z": 1, "a": {},"b":[2],"c":null}"#,
            ),
            (r#"{"b": 1}"#, r#"{"b": 1,"b":[2],"c":null}"#),
        ] {
            let text = append(text, members).unwrap();
            let compact = |text: &str| text.split_whitespace().collect::<String>();
            assert_eq!(compact(&text), compact(expected));
            assert_eq!(parse(text.as_bytes()).unwrap()["b"], json!([2]));
        }
        for text in ["[]", "{\"a\"", "1"] {
            assert_eq!(append(text, members), None, "{text}");
        }
    }
}
