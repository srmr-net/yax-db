//! Write the XPath XML representation of JSON in node-table order.
use super::{Atomic, Item, Node, NodeKind, Result, Sequence, TYPE, ValueKind, collections};
use crate::query::{FN, schema};
use crate::query::ErrorCode::{FOJS0006, FOJS0007};
use crate::query::operators::Fault;
use crate::Document;
use std::{collections::HashSet, fmt::Write};

const INVALID: Fault = (FOJS0006, "invalid XML representation of JSON");
const ESCAPE: Fault = (FOJS0007, "invalid JSON escape sequence");
const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];

fn boolean(s: &str) -> Result<bool> {
    match s.trim_matches(SPACE) {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(INVALID),
    }
}

#[derive(Default)]
struct Attributes<'a> {
    key: Option<&'a str>,
    escaped_key: bool,
    escaped: bool,
}

fn attributes(d: &Document, p: usize) -> Result<Attributes<'_>> {
    let mut attrs = Attributes::default();
    for i in d.table().attributes(p).ok_or(INVALID)? {
        let name = d.name(i).ok_or(INVALID)?;
        let value = d.value(i).ok_or(INVALID)?;
        match (name.uri, name.local) {
            ("", "key") => attrs.key = Some(value),
            ("", "escaped-key") => attrs.escaped_key = boolean(value)?,
            ("", "escaped") => attrs.escaped = boolean(value)?,
            ("" | FN, _) => return Err(INVALID),
            _ => (), // Foreign metadata, including xml:base and xsi:type.
        }
    }
    Ok(attrs)
}
const ASCII_BACKSPACE: u16 = 8;
const ASCII_TAB: u16 = 9;
const ASCII_LINE_FEED: u16 = 10;
const ASCII_FORM_FEED: u16 = 12;
const ASCII_CARRIAGE_RETURN: u16 = 13;
const UNICODE_HEX_DIGITS: usize = 4;
const HEX_RADIX: u32 = 16;

// Keep existing escape spelling in the output. Compare keys as UTF-16
// units so surrogate pairs and literal supplementary characters agree.
fn quote(
    out: &mut String,
    text: &str,
    escaped: bool,
    mut key: Option<&mut Vec<u16>>,
) -> Result<()> {
    out.push('"');
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if escaped && c == '\\' {
            let next = chars.next().ok_or(ESCAPE)?;
            out.push('\\');
            out.push(next);
            let unit = match next {
                '"' | '/' | '\\' => next as u16,
                'b' => ASCII_BACKSPACE,
                'f' => ASCII_FORM_FEED,
                'n' => ASCII_LINE_FEED,
                'r' => ASCII_CARRIAGE_RETURN,
                't' => ASCII_TAB,
                'u' => {
                    let mut unit = 0;
                    for _ in 0..UNICODE_HEX_DIGITS {
                        let hex = chars.next().ok_or(ESCAPE)?;
                        unit = unit * HEX_RADIX as u16 + hex.to_digit(HEX_RADIX).ok_or(ESCAPE)? as u16;
                        out.push(hex);
                    }
                    unit
                }
                _ => return Err(ESCAPE),
            };
            if let Some(k) = &mut key {
                k.push(unit);
            }
            continue;
        }
        if let Some(k) = &mut key {
            k.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
        match c {
            '"' | '/' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\u{8}' => out.push_str(r"\b"),
            '\u{c}' => out.push_str(r"\f"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if c.is_control() => write!(out, "\\u{:04X}", c as u32).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"');
    Ok(())
}

fn scalar(
    d: &Document,
    start: usize,
    end: usize,
    local: &str,
    escaped: bool,
    out: &mut String,
) -> Result<()> {
    let mut text = String::new();
    for p in start..end {
        match d.table().records()[p].kind() {
            NodeKind::Value(ValueKind::Text) => text.push_str(d.value(p).ok_or(INVALID)?),
            NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_)) => (),
            _ => return Err(INVALID),
        }
    }
    match local {
        "string" => quote(out, &text, escaped, None)?,
        "null" if text.is_empty() => out.push_str("null"),
        "boolean" => out.push_str(if boolean(&text)? { "true" } else { "false" }),
        "number" => {
            let n = schema::parse_double(&text)
                .filter(|n| n.is_finite())
                .ok_or(INVALID)?;
            out.push_str(&Atomic::Double(n).string_value());
        }
        _ => return Err(INVALID),
    }
    Ok(())
}

struct Container {
    end: usize,
    keys: Option<HashSet<Vec<u16>>>,
    empty: bool,
}

fn newline(out: &mut String, depth: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', depth * 2));
}

pub(super) fn convert(node: &Node<'_>, options: Option<&Sequence<'_>>) -> Result<String> {
    let mut indent = false;
    if let Some(options) = options {
        for (k, v) in collections::function(options)?.as_map().ok_or(TYPE)? {
            if matches!(k.primitive(), Atomic::String(s) if s == "indent") {
                let [Item::Atomic(Atomic::Boolean(b))] = v.as_slice() else {
                    return Err(TYPE);
                };
                indent = *b;
            }
        }
    }
    let d = node.document();
    let table = d.table();
    let mut p = node.pre();
    let end = p + table.records()[p].subtree_size() as usize;
    match node.kind() {
        NodeKind::Document => p += 1,
        NodeKind::Element(_) => (),
        _ => return Err(INVALID),
    }
    let mut out = String::new();
    let mut stack: Vec<Container> = vec![];
    let mut root = false;
    // A container ends at its first following record. Close all completed
    // ancestors before consuming the next sibling, without Rust recursion.
    loop {
        while stack.last().is_some_and(|c| c.end == p) {
            let c = stack.pop().unwrap();
            if indent && !c.empty {
                newline(&mut out, stack.len());
            }
            out.push(if c.keys.is_some() { '}' } else { ']' });
        }
        if p == end {
            break;
        }
        let record = &table.records()[p];
        match record.kind() {
            NodeKind::Element(_) => (),
            NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_)) => {
                p += 1;
                continue;
            }
            NodeKind::Value(ValueKind::Text)
                if d.value(p).ok_or(INVALID)?.trim_matches(SPACE).is_empty() =>
            {
                p += 1;
                continue;
            }
            _ => return Err(INVALID),
        }
        let name = d.name(p).filter(|n| n.uri == FN).ok_or(INVALID)?;
        let attrs = attributes(d, p)?;
        let depth = stack.len();
        if let Some(parent) = stack.last_mut() {
            if !parent.empty {
                out.push(',');
            }
            parent.empty = false;
            if indent {
                newline(&mut out, depth);
            }
            if let Some(keys) = &mut parent.keys {
                let mut decoded = vec![];
                quote(
                    &mut out,
                    attrs.key.ok_or(INVALID)?,
                    attrs.escaped_key,
                    Some(&mut decoded),
                )?;
                if !keys.insert(decoded) {
                    return Err(INVALID);
                }
                out.push(':');
                if indent {
                    out.push(' ');
                }
            } else if attrs.key.is_some() {
                return Err(INVALID);
            }
        } else if root {
            return Err(INVALID);
        } else {
            root = true;
        }
        let next = p + record.subtree_size() as usize;
        p = table.attributes(p).ok_or(INVALID)?.end;
        if matches!(name.local, "array" | "map") {
            let map = name.local == "map";
            out.push(if map { '{' } else { '[' });
            stack.push(Container {
                end: next,
                keys: map.then(HashSet::new),
                empty: true,
            });
        } else {
            scalar(d, p, next, name.local, attrs.escaped, &mut out)?;
            p = next;
        }
    }
    if !root {
        return Err(INVALID);
    }
    Ok(out)
}
