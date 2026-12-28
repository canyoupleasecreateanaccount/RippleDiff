//! What docs/INTERFACE.md promises for every 1.x version: the schemas only
//! grow, and the options, exit codes and diagnostic codes named there are
//! those of the program.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn json(path: &str) -> Value {
    serde_json::from_str(&read(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Who a schema is a promise to: those who read the files RippleDiff
/// writes, or those who write files for it.
#[derive(Clone, Copy, PartialEq)]
enum For {
    Readers,
    Writers,
}

fn strings(v: &Value) -> BTreeSet<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Whether `now` keeps what `released` promised; what it does not keep goes
/// to `broken`, by place.
fn keeps(released: &Value, now: &Value, whom: For, at: &str, broken: &mut Vec<String>) {
    let (Some(old), Some(new)) = (released.as_object(), now.as_object()) else {
        if released != now {
            broken.push(format!("{at}: {released} is now {now}"));
        }
        return;
    };
    for (key, before) in old {
        let place = format!("{at}/{key}");
        // Texts say the same in other words.
        if ["description", "title", "$id"].contains(&key.as_str()) && before.is_string() {
            continue;
        }
        let Some(after) = new.get(key) else {
            broken.push(format!("{place} is gone"));
            continue;
        };
        match key.as_str() {
            "properties" | "$defs" => {
                for (name, field) in before.as_object().unwrap() {
                    let place = format!("{place}/{name}");
                    match after.get(name) {
                        Some(field_now) => keeps(field, field_now, whom, &place, broken),
                        None => broken.push(format!("{place} is gone")),
                    }
                }
            }
            "enum" => {
                for value in before.as_array().unwrap() {
                    if !after.as_array().is_some_and(|a| a.contains(value)) {
                        broken.push(format!("{place}: {value} is gone"));
                    }
                }
            }
            "required" => {
                let (before, after) = (strings(before), strings(after));
                let changed: Vec<_> = match whom {
                    For::Readers => before.difference(&after).collect(),
                    For::Writers => after.difference(&before).collect(),
                };
                if !changed.is_empty() {
                    broken.push(format!("{place}: {changed:?}"));
                }
            }
            "oneOf" | "anyOf" | "allOf" => {
                let (before, after) = (before.as_array().unwrap(), after.as_array().unwrap());
                if before.len() > after.len() {
                    broken.push(format!("{place}: {} are gone", before.len() - after.len()));
                }
                for (i, (b, a)) in before.iter().zip(after).enumerate() {
                    keeps(b, a, whom, &format!("{place}/{i}"), broken);
                }
            }
            _ => keeps(before, after, whom, &place, broken),
        }
    }
    // Something new that every file has to have, or a new limit.
    for key in new.keys().filter(|k| !old.contains_key(*k)) {
        if !["description", "title", "$comment"].contains(&key.as_str())
            && !(key == "required" && whom == For::Readers)
        {
            broken.push(format!("{at}/{key} is new"));
        }
    }
}

/// Fields are only added until 2.0: `docs/schema/1.0` holds the schemas as
/// they were released.
#[test]
fn schemas_only_grow() {
    for (name, whom) in [("analysis", For::Readers), ("scenario", For::Writers)] {
        let mut broken = Vec::new();
        keeps(
            &json(&format!("docs/schema/1.0/{name}.schema.json")),
            &json(&format!("docs/schema/{name}.schema.json")),
            whom,
            name,
            &mut broken,
        );
        assert!(broken.is_empty(), "{broken:#?}");
    }
}

#[test]
fn a_schema_that_drops_or_requires_something_is_noticed() {
    let released = serde_json::json!({
        "type": "object",
        "required": ["a"],
        "properties": {"a": {"type": "string", "enum": ["x", "y"]}, "b": {"type": "integer"}},
    });
    let broken = |change: &dyn Fn(&mut Value), whom: For| {
        let mut now = released.clone();
        change(&mut now);
        let mut broken = Vec::new();
        keeps(&released, &now, whom, "", &mut broken);
        broken
    };
    let add = |v: &mut Value| v["properties"]["c"] = serde_json::json!({"type": "null"});
    let value = |v: &mut Value| v["properties"]["a"]["enum"] = serde_json::json!(["x", "y", "z"]);
    let require = |v: &mut Value| v["required"] = serde_json::json!(["a", "b"]);
    let relax = |v: &mut Value| v["required"] = serde_json::json!([]);
    let drop = |v: &mut Value| {
        v["properties"].as_object_mut().unwrap().remove("b");
    };
    let retype = |v: &mut Value| v["properties"]["b"]["type"] = "string".into();
    let less = |v: &mut Value| v["properties"]["a"]["enum"] = serde_json::json!(["x"]);
    for whom in [For::Readers, For::Writers] {
        assert!(broken(&add, whom).is_empty());
        assert!(broken(&value, whom).is_empty());
        assert_eq!(broken(&drop, whom).len(), 1);
        assert_eq!(broken(&retype, whom).len(), 1);
        assert_eq!(broken(&less, whom).len(), 1);
    }
    assert!(broken(&require, For::Readers).is_empty());
    assert_eq!(broken(&require, For::Writers).len(), 1);
    assert_eq!(broken(&relax, For::Readers).len(), 1);
    assert!(broken(&relax, For::Writers).is_empty());
}

/// Every field says what it means, itself or through the type it refers to.
#[test]
fn every_field_of_the_schemas_is_described() {
    fn walk(schema: &Value, at: &str, defs: &Value, bare: &mut Vec<String>) {
        let Some(map) = schema.as_object() else {
            return;
        };
        // A condition names fields that are described where they are defined.
        for (key, value) in map.iter().filter(|(k, _)| *k != "if") {
            if key == "properties" {
                for (name, field) in value.as_object().unwrap() {
                    let named = field["$ref"]
                        .as_str()
                        .and_then(|r| r.strip_prefix("#/$defs/"))
                        .is_some_and(|d| defs[d]["description"].is_string());
                    if !field["description"].is_string() && !named {
                        bare.push(format!("{at}.{name}"));
                    }
                }
            }
            match value {
                Value::Object(_) => walk(value, &format!("{at}.{key}"), defs, bare),
                Value::Array(items) => {
                    for item in items {
                        walk(item, &format!("{at}.{key}"), defs, bare);
                    }
                }
                _ => {}
            }
        }
    }
    for name in ["analysis", "scenario"] {
        let schema = json(&format!("docs/schema/{name}.schema.json"));
        let mut bare = Vec::new();
        walk(&schema, name, &schema["$defs"], &mut bare);
        assert!(bare.is_empty(), "{bare:#?}");
    }
}

/// The names in the first column of the tables below a heading.
fn first_column(document: &str, heading: &str) -> BTreeSet<String> {
    let from = document
        .find(&format!("\n## {heading}\n"))
        .unwrap_or_else(|| panic!("no section {heading}"));
    let section = &document[from + 4..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    section
        .lines()
        .filter_map(|l| l.strip_prefix("| "))
        .filter_map(|l| l.split(" | ").next())
        .map(|c| c.trim_matches('`').to_owned())
        .collect()
}

#[test]
fn the_interface_page_lists_the_options_of_the_program() {
    let help = Command::new(env!("CARGO_BIN_EXE_ripplediff"))
        .args(["analyze", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let options: BTreeSet<String> = help
        .lines()
        .filter_map(|l| {
            l.trim_start()
                .split("--")
                .nth(1)
                .filter(|_| l.trim_start().starts_with('-'))
        })
        .map(|l| {
            let name: String = l
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                .collect();
            format!("--{name}")
        })
        .filter(|o| o != "--help")
        .collect();
    let listed: BTreeSet<String> = first_column(&read("docs/INTERFACE.md"), "Command line")
        .into_iter()
        .filter(|c| c.starts_with("--"))
        .map(|c| c.split(' ').next().unwrap().to_owned())
        .collect();
    assert!(options.contains("--explore"), "{help}");
    assert_eq!(options, listed);
}

/// A diagnostic code the source names is in the table, and the other way
/// round.
#[test]
fn the_interface_page_lists_the_diagnostic_codes() {
    fn codes(text: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for (i, _) in text.match_indices("\"RD") {
            let code: String = text[i + 1..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if code.len() > 2 && code[2..].chars().all(|c| c.is_ascii_digit()) {
                found.insert(code);
            }
        }
        found
    }
    fn walk(dir: PathBuf, found: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.append(&mut codes(&std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut used = BTreeSet::new();
    walk(root().join("src"), &mut used);
    let page = read("docs/INTERFACE.md");
    let listed: BTreeSet<String> = page
        .lines()
        .filter_map(|l| l.strip_prefix("| RD"))
        .map(|l| format!("RD{}", l.split(' ').next().unwrap()))
        .collect();
    assert!(!used.is_empty());
    assert_eq!(used, listed);
}
