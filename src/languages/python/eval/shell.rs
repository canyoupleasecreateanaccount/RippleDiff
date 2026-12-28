//! `shlex.split`, `shlex.quote` and `shlex.join` of known text.

use crate::languages::python::value::{ListKind, Value};

/// The characters `shlex.quote` leaves without quotes: those of `[\w@%+=:,./-]`
/// in ASCII.
fn is_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)
}

fn quoted(text: &str) -> String {
    if text.is_empty() {
        "''".to_owned()
    } else if text.chars().all(is_safe) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\"'\"'"))
    }
}

/// Where the reader of `shlex.split` is: between words, in one, in quotes,
/// or behind a backslash in one of the last two.
#[derive(Clone, Copy)]
enum At {
    Between,
    Word,
    Quotes(char),
    Escape(Option<char>),
}

/// The words of a command line as a POSIX shell splits it, without
/// comments; the message of the `ValueError` when a quote stays open.
fn split(text: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut at = At::Between;
    for c in text.chars() {
        at = match at {
            At::Between if matches!(c, ' ' | '\t' | '\r' | '\n') => At::Between,
            At::Word if matches!(c, ' ' | '\t' | '\r' | '\n') => {
                words.push(std::mem::take(&mut word));
                At::Between
            }
            At::Between | At::Word => match c {
                '\\' => At::Escape(None),
                '\'' | '"' => At::Quotes(c),
                _ => {
                    word.push(c);
                    At::Word
                }
            },
            At::Quotes(open) if c == open => At::Word,
            At::Quotes('"') if c == '\\' => At::Escape(Some('"')),
            At::Quotes(open) => {
                word.push(c);
                At::Quotes(open)
            }
            At::Escape(inside) => {
                // Between double quotes only a quote and a backslash can be
                // escaped.
                if inside.is_some_and(|quote| c != '\\' && c != quote) {
                    word.push('\\');
                }
                word.push(c);
                inside.map_or(At::Word, At::Quotes)
            }
        };
    }
    match at {
        At::Between => {}
        At::Word => words.push(word),
        At::Quotes(_) => return Err("No closing quotation"),
        At::Escape(_) => return Err("No escaped character"),
    }
    Ok(words)
}

/// What a function of `shlex` gives for these arguments, or the message of
/// its `ValueError`; `None` for arguments whose text is not known and for
/// the other functions.
pub(super) fn call(function: &str, args: &[Value]) -> Option<Result<Value, &'static str>> {
    let text = |v: &Value| match v {
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    };
    let [arg] = args else {
        return None;
    };
    match function {
        "split" => Some(
            split(&text(arg)?)
                .map(|words| Value::list(words.iter().map(|w| Value::str(w)).collect())),
        ),
        "quote" => Some(Ok(Value::str(&quoted(&text(arg)?)))),
        "join" => {
            let items = match arg {
                Value::List(l) if l.kind == ListKind::Plain => l.borrow().to_vec(),
                Value::Tuple(t) => t.to_vec(),
                _ => return None,
            };
            let words: Option<Vec<String>> =
                (items.iter()).map(|w| Some(quoted(&text(w)?))).collect();
            Some(Ok(Value::str(&words?.join(" "))))
        }
        _ => None,
    }
}
