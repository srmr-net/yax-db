//! Prefer independent checks for literals before falling back to XPath expressions.
use super::{Atomic, Item, NodeKind, ValueKind, equal, literal, xml};

pub(super) enum Expected {
    Atom(Atomic),
    Text(String),
    EmptyElement(String),
    Array(Vec<Vec<Expected>>),
    Map(Vec<(Atomic, Vec<Expected>)>),
}

pub(super) fn parse(text: &str) -> Option<Vec<Expected>> {
    sequence(text, 0)
}

// Split only at the current nesting level. XPath doubles the delimiter to
// escape a quote, so consecutive quotes leave the quoting state unchanged.
fn parts(text: &str, separator: char) -> Option<Vec<&str>> {
    let mut stack = Vec::new();
    let mut quote = None;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, ch) in text.char_indices() {
        if let Some(q) = quote {
            if q == ch {
                quote = None
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            '{' => stack.push('}'),
            ')' | ']' | '}' => {
                if stack.pop() != Some(ch) {
                    return None;
                }
            }
            c if c == separator && stack.is_empty() => {
                parts.push(text[start..i].trim());
                start = i + c.len_utf8()
            }
            _ => (),
        }
    }
    if quote.is_some() || !stack.is_empty() {
        return None;
    }
    if !text.trim().is_empty() {
        parts.push(text[start..].trim())
    }
    Some(parts)
}

fn sequence(text: &str, depth: usize) -> Option<Vec<Expected>> {
    if depth > 64 {
        return None;
    }
    let mut out = Vec::new();
    for term in parts(text, ',')? {
        if term.is_empty() {
            return None;
        }
        if let Some(body) = term.strip_prefix('(') {
            out.extend(sequence(body.strip_suffix(')')?, depth + 1)?);
        } else if let Some(body) = term.strip_prefix('[') {
            let members = parts(body.strip_suffix(']')?, ',')?
                .into_iter()
                .map(|s| {
                    if s.is_empty() {
                        None
                    } else {
                        sequence(s, depth + 1)
                    }
                })
                .collect::<Option<_>>()?;
            out.push(Expected::Array(members));
        } else if let Some(body) = term.strip_prefix("map") {
            let body = body.trim_start().strip_prefix('{')?.strip_suffix('}')?;
            let mut entries = Vec::new();
            for entry in parts(body, ',')? {
                let pair = parts(entry, ':')?;
                let [key, value] = pair.as_slice() else {
                    return None;
                };
                if value.is_empty() {
                    return None;
                }
                entries.push((literal(key)?, sequence(value, depth + 1)?));
            }
            out.push(Expected::Map(entries));
        } else if let Some(body) = term.strip_prefix("element #") {
            // QT4 literal unprefixed names with empty content.
            let (name, content) = body.split_once('{')?;
            let name = name.trim_end();
            if content.trim() != "}"
                || !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            {
                return None;
            }
            out.push(Expected::EmptyElement(format!("<{name}/>")));
        } else if let Some(body) = term.strip_prefix("text") {
            let body = body.trim_start().strip_prefix('{')?.strip_suffix('}')?;
            let Atomic::String(value) = literal(body)? else {
                return None;
            };
            if value.is_empty() {
                return None;
            }
            out.push(Expected::Text(value));
        } else {
            out.push(Expected::Atom(literal(term)?));
        }
    }
    Some(out)
}

fn item_matches(got: &Item<'_>, want: &Expected) -> bool {
    match (got, want) {
        (Item::Node(n), Expected::Text(value)) => {
            n.kind() == NodeKind::Value(ValueKind::Text) && n.string_value() == *value
        }
        (Item::Node(n), Expected::EmptyElement(xml)) => {
            matches!(n.kind(), NodeKind::Element(_))
                && xml::matches(std::slice::from_ref(got), xml, true, false).unwrap_or(false)
        }
        (Item::Atomic(a), Expected::Atom(b)) => {
            // Unlike value equality, deep equality treats two NaNs as equal.
            matches!((a.primitive(), b.primitive()), (Atomic::Double(x), Atomic::Double(y)) if x.is_nan() && y.is_nan())
                || equal(a.clone(), b.clone())
        }
        (Item::Function(f), Expected::Array(members)) => f.as_array().is_some_and(|a| {
            a.len() == members.len() && a.iter().zip(members).all(|(v, w)| matches(v, w, false))
        }),
        (Item::Function(f), Expected::Map(entries)) => f.as_map().is_some_and(|m| {
            unordered(m, entries, |(k, v), (key, value)| {
                equal(k.clone(), key.clone()) && matches(v, value, false)
            })
        }),
        _ => false,
    }
}

// Consume each matching item once. Only the outer sequence is permuted.
fn unordered<T, U>(actual: &[T], expected: &[U], same: impl Fn(&T, &U) -> bool) -> bool {
    if actual.len() != expected.len() {
        return false;
    }
    let mut remaining: Vec<_> = actual.iter().collect();
    for wanted in expected {
        let Some(i) = remaining.iter().position(|v| same(v, wanted)) else {
            return false;
        };
        remaining.swap_remove(i);
    }
    true
}
pub(super) fn matches(items: &[Item<'_>], expected: &[Expected], permutation: bool) -> bool {
    if permutation {
        unordered(items, expected, item_matches)
    } else {
        items.len() == expected.len() && items.iter().zip(expected).all(|(i, e)| item_matches(i, e))
    }
}
