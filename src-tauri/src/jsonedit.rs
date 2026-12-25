//! Add or remove one server in the `mcpServers` object of a JSON settings file, and keep
//! every other byte (D113).
//!
//! The file is the user's: other programs' entries, their keys and their order stay as they
//! are, so the file is not written again from parsed values. A file that is not one JSON
//! object is refused, and the caller then writes nothing.

use serde_json::{Map, Value};
use std::ops::Range;

const SERVERS: &str = "mcpServers";

/// The server entries of a settings file. A file that is empty has none.
pub fn servers(text: &str) -> Result<Map<String, Value>, String> {
    Ok(match parse(text)?.remove(SERVERS) {
        None => Map::new(),
        Some(Value::Object(servers)) => servers,
        Some(_) => return Err("`mcpServers` in this file is not an object.".into()),
    })
}

fn split_bom(text: &str) -> (&str, &str) {
    text.split_at(if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 })
}

fn parse(text: &str) -> Result<Map<String, Value>, String> {
    let (_, body) = split_bom(text);
    if body.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(body) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err("This file is not a JSON object.".into()),
        Err(e) => Err(format!("This file is not valid JSON: {e}")),
    }
}

/// Set `mcpServers.<name>` to `entry`.
pub fn set(text: &str, name: &str, entry: &Value) -> Result<String, String> {
    let (bom, body) = split_bom(text);
    let mut wanted = parse(text)?;
    servers(text)?;
    wanted.entry(SERVERS).or_insert_with(|| Value::Object(Map::new()))[name] = entry.clone();
    let out = if body.trim().is_empty() {
        pretty(&Value::Object(wanted.clone())) + "\n"
    } else {
        let top = members(body, 0)?;
        match top.find(SERVERS)? {
            Some(at) => {
                let servers = members(body, at.value.start)?;
                match servers.find(name)? {
                    Some(old) => splice(body, old.value.clone(), &indented(body, entry, &indent_of(body, old.key))),
                    None => insert(body, &servers, name, entry),
                }
            }
            None => insert(body, &top, SERVERS, &Value::Object([(name.to_string(), entry.clone())].into_iter().collect())),
        }
    };
    checked(format!("{bom}{out}"), wanted)
}

/// Take `mcpServers.<name>` out. A file without it comes back as it is.
pub fn remove(text: &str, name: &str) -> Result<String, String> {
    let (bom, body) = split_bom(text);
    if !servers(text)?.contains_key(name) {
        return Ok(text.to_string());
    }
    let mut wanted = parse(text)?;
    if let Some(servers) = wanted.get_mut(SERVERS).and_then(Value::as_object_mut) {
        servers.remove(name);
    }
    let at = members(body, 0)?.find(SERVERS)?.ok_or("`mcpServers` is gone.")?.value.start;
    let object = members(body, at)?;
    object.find(name)?;
    let i = object.list.iter().position(|m| m.name == name).ok_or("The entry is gone.")?;
    let cut = match (i.checked_sub(1), object.list.get(i + 1)) {
        (_, Some(next)) => object.list[i].key..next.key,
        (Some(before), None) => object.list[before].value.end..object.list[i].value.end,
        (None, None) => object.open + 1..object.close,
    };
    checked(format!("{bom}{}", splice(body, cut, "")), wanted)
}

/// The last lock: the new text must parse to exactly the old values with the one change.
fn checked(out: String, wanted: Map<String, Value>) -> Result<String, String> {
    (parse(&out)? == wanted).then_some(out).ok_or_else(|| concat!(app_name!(), " could not change this file safely, so it did not.").into())
}

struct Member {
    name: String,
    /// Where the key starts.
    key: usize,
    value: Range<usize>,
}

struct Object {
    /// The `{` and the `}`.
    open: usize,
    close: usize,
    list: Vec<Member>,
}

impl Object {
    /// Two members with one name mean that readers can differ on which one counts.
    fn find(&self, name: &str) -> Result<Option<&Member>, String> {
        let mut found = self.list.iter().filter(|m| m.name == name);
        match (found.next(), found.next()) {
            (one, None) => Ok(one),
            _ => Err(format!("This file has `{name}` two times in one object.")),
        }
    }
}

fn skip_space(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// The byte after the string that starts at `at`.
fn skip_string(text: &[u8], mut at: usize) -> usize {
    at += 1;
    while let Some(c) = text.get(at) {
        match c {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    at
}

fn skip_value(text: &[u8], mut at: usize) -> usize {
    let mut depth = 0;
    while let Some(c) = text.get(at) {
        match c {
            b'"' => {
                at = skip_string(text, at);
                if depth == 0 {
                    return at;
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return at,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            b',' if depth == 0 => return at,
            c if depth == 0 && c.is_ascii_whitespace() => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

/// The members of the object that starts at or after `from`, in a text that already parsed.
fn members(text: &str, from: usize) -> Result<Object, String> {
    let bytes = text.as_bytes();
    let bad = || concat!(app_name!(), " could not read this file.").to_string();
    let open = skip_space(bytes, from);
    if bytes.get(open) != Some(&b'{') {
        return Err(bad());
    }
    let mut list = Vec::new();
    let mut at = skip_space(bytes, open + 1);
    while bytes.get(at) == Some(&b'"') {
        let key = at;
        at = skip_string(bytes, at);
        let name = serde_json::from_str(text.get(key..at).ok_or_else(bad)?).map_err(|_| bad())?;
        at = skip_space(bytes, at);
        if bytes.get(at) != Some(&b':') {
            return Err(bad());
        }
        let start = skip_space(bytes, at + 1);
        let end = skip_value(bytes, start);
        list.push(Member { name, key, value: start..end });
        at = skip_space(bytes, end);
        if bytes.get(at) == Some(&b',') {
            at = skip_space(bytes, at + 1);
        }
    }
    if bytes.get(at) != Some(&b'}') {
        return Err(bad());
    }
    Ok(Object { open, close: at, list })
}

/// The white space at the start of the line of `at`.
fn indent_of(text: &str, at: usize) -> String {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    text[start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// The value in the style of the file: on one line when the file is one line.
fn indented(text: &str, value: &Value, indent: &str) -> String {
    if !text.trim().contains('\n') && text.trim().len() > 2 {
        return value.to_string();
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    pretty(value).replace('\n', &format!("{newline}{indent}"))
}

/// Put a new member after the last one.
fn insert(text: &str, object: &Object, name: &str, value: &Value) -> String {
    let key = Value::String(name.into()).to_string();
    let one_line = !text.trim().contains('\n') && text.trim().len() > 2;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let outer = indent_of(text, object.open);
    let inner = object.list.first().map(|m| indent_of(text, m.key)).filter(|i| i.len() > outer.len()).unwrap_or_else(|| format!("{outer}  "));
    let value = indented(text, value, &inner);
    let member = if one_line { format!("{key}:{value}") } else { format!("{key}: {value}") };
    match object.list.last() {
        Some(last) if one_line => splice(text, last.value.end..last.value.end, &format!(",{member}")),
        Some(last) => splice(text, last.value.end..last.value.end, &format!(",{newline}{inner}{member}")),
        None if one_line => splice(text, object.open + 1..object.close, &member),
        None => splice(text, object.open + 1..object.close, &format!("{newline}{inner}{member}{newline}{outer}")),
    }
}

fn splice(text: &str, range: Range<usize>, new: &str) -> String {
    format!("{}{new}{}", &text[..range.start], &text[range.end..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry() -> Value {
        json!({ "command": "/Applications/Margin.app/Contents/MacOS/margin", "args": ["--mcp", "--connection", "ab"] })
    }

    const OTHERS: &str = "{\n    \"globalShortcut\": \"Alt+Space\",\n    \"mcpServers\": {\n        \"other\": {\"command\": \"x\", \"args\": [\"a\\\"}\", 1.50, 1e3], \"env\": {\"KEY\": \"s3cr\\u00e9t\"}},\n        \"ünïcode\" : { \"command\":\"y\" }\n    },\n    \"preferences\": { \"z\": [ ] ,\"a\":null }\n}\n";

    #[test]
    fn every_other_byte_stays() {
        for text in [
            OTHERS.to_string(),
            OTHERS.replace('\n', "\r\n"),
            format!("\u{feff}{OTHERS}"),
            r#"{"mcpServers":{"other":{"command":"x"}},"n":12345678901234567890}"#.to_string(),
            "{\n\t\"mcpServers\": {\n\t\t\"other\": {}\n\t}\n}".to_string(),
        ] {
            let added = set(&text, "margin-work", &entry()).unwrap();
            assert_eq!(servers(&added).unwrap()["margin-work"], entry(), "{added}");
            // The old bytes are one head and one tail of the new ones.
            let head = text.bytes().zip(added.bytes()).take_while(|(a, b)| a == b).count();
            let tail = text.bytes().rev().zip(added.bytes().rev()).take_while(|(a, b)| a == b).count();
            assert!(head + tail >= text.len(), "{added}");
            assert_eq!(remove(&added, "margin-work").unwrap(), text, "{added}");
            // A change of the entry keeps the rest too.
            let other = set(&added, "margin-work", &json!({ "command": "new" })).unwrap();
            assert_eq!(remove(&other, "margin-work").unwrap(), text);
        }
    }

    #[test]
    fn a_member_in_the_middle_or_alone_comes_out_clean() {
        let three = "{\n  \"mcpServers\": {\n    \"a\": 1,\n    \"b\": 2,\n    \"c\": 3\n  }\n}\n";
        assert_eq!(remove(three, "a").unwrap(), "{\n  \"mcpServers\": {\n    \"b\": 2,\n    \"c\": 3\n  }\n}\n");
        assert_eq!(remove(three, "b").unwrap(), "{\n  \"mcpServers\": {\n    \"a\": 1,\n    \"c\": 3\n  }\n}\n");
        assert_eq!(remove(three, "c").unwrap(), "{\n  \"mcpServers\": {\n    \"a\": 1,\n    \"b\": 2\n  }\n}\n");
        assert_eq!(remove(r#"{"mcpServers":{"a":1},"x":2}"#, "a").unwrap(), r#"{"mcpServers":{},"x":2}"#);
        assert_eq!(remove(three, "d").unwrap(), three);
    }

    #[test]
    fn a_file_that_is_missing_empty_or_has_no_servers_gets_them() {
        for text in ["", "  \n", "{}", "{\n}", "{\"a\":1}", "{\n  \"a\": {\"mcpServers\": {}}\n}\n", "{\"mcpServers\":{}}"] {
            let added = set(text, "margin-work", &entry()).unwrap();
            assert_eq!(servers(&added).unwrap().len(), 1, "{added}");
            assert_eq!(servers(&remove(&added, "margin-work").unwrap()).unwrap().len(), 0);
        }
    }

    #[test]
    fn a_broken_file_is_refused() {
        for bad in ["{", "[]", "42", "{\"mcpServers\": []}", "{\"mcpServers\": {},}", "// comment\n{}", "{\"mcpServers\":{},\"mcpServers\":{\"a\":1}}", "{\"mcpServers\":{\"margin-work\":1,\"margin-work\":2}}"] {
            assert!(set(bad, "margin-work", &entry()).is_err(), "{bad}");
            assert!(remove(bad, "margin-work").map_or(true, |out| out == bad), "{bad}");
        }
    }
}
