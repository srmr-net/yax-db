//! Keep object members in source order until the XPath duplicate-key policy
//! has been applied. Deserializing directly into a JSON map loses earlier values.
use super::{Atomic, BuildError, DocumentBuilder, DynamicContext, FunctionItem, Item, Name, Node, Result, Sequence, TYPE, collections, read_text, resolve_uri, strings};
use crate::query::{Arc, Bindings, Error, FN, types, validation};
use crate::query::ErrorCode::{FOJS0001, FOJS0003, FOJS0005, FOJS0006, FONS0005, FOUT1170};
use crate::query::functions::signatures;
use crate::query::operators::Fault;
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::collections::HashSet;
use std::fmt::{self, Write};

#[derive(Clone, Copy, PartialEq)]
enum Duplicates {
    First,
    Last,
    Reject,
    Retain,
}

struct Options<'a> {
    fallback: Option<FunctionItem<'a>>,
    validate: bool,
    duplicates: Duplicates,
    escape: bool,
}

const INVALID: Fault = (FOJS0005, "invalid JSON option");

impl<'a> Options<'a> {
    fn parse(
        xml: bool,
        options: Option<&Sequence<'a>>,
        namespaces: &Arc<Bindings>,
    ) -> Result<Self> {
        let mut fallback = None;
        let mut policy = None;
        let mut escape = false;
        let mut validate = false;
        if let Some(items) = options {
            for (k, value) in collections::function(items)?.as_map().ok_or(TYPE)? {
                let Atomic::String(key) = k.primitive() else {
                    continue;
                };
                let boolean = || match value.as_slice() {
                    [Item::Atomic(Atomic::Boolean(b))] => Ok(*b),
                    _ => Err(TYPE),
                };
                match key.as_str() {
                    "duplicates" => {
                        if value.len() != 1 {
                            return Err(TYPE);
                        }
                        policy = Some(strings::string(value)?)
                    }
                    "escape" => escape = boolean()?,
                    "validate" if xml => validate = boolean()?,
                    // No nonstandard extensions are enabled. Accept valid JSON
                    // under either value of the implementation-defined option.
                    "liberal" => {
                        boolean()?;
                    }
                    "fallback" => {
                        let converted = types::convert(
                            value.clone(),
                            Some(&signatures::json_fallback()),
                            namespaces,
                        )
                        .map_err(|_| TYPE)?;
                        fallback = Some(collections::function(&converted)?.clone());
                    }
                    // Options not defined for this function are ignored.
                    _ => (),
                }
            }
        }
        if escape && fallback.is_some() {
            return Err(INVALID);
        }
        let duplicates = match policy.as_deref() {
            Some("use-first") => Duplicates::First,
            Some("use-last") if !xml => Duplicates::Last,
            Some("reject") => Duplicates::Reject,
            Some("retain") if xml && !validate => Duplicates::Retain,
            None if xml && !validate => Duplicates::Retain,
            None if validate => Duplicates::Reject,
            None => Duplicates::First,
            _ => return Err(INVALID),
        };
        Ok(Self {
            fallback,
            duplicates,
            escape,
            validate,
        })
    }
    fn string(&self, s: &mut String) {
        if self.escape {
            let mut escaped = String::new();
            for c in s.chars() {
                match c {
                    '\n' => escaped.push_str(r"\n"),
                    '\r' => escaped.push_str(r"\r"),
                    '\t' => escaped.push_str(r"\t"),
                    '\u{8}' => escaped.push_str(r"\b"),
                    '\u{c}' => escaped.push_str(r"\f"),
                    c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {
                        let _ = write!(escaped, "\\u{:04X}", c as u32);
                    }
                    _ => escaped.push(c),
                }
            }
            *s = escaped;
        } else {
            *s = s.replace(
                |c: char| {
                    (c < ' ' && !matches!(c, '\t' | '\r' | '\n'))
                        || matches!(c, '\u{fffe}' | '\u{ffff}')
                },
                "\u{fffd}",
            );
        }
    }

    fn normalize<'s>(
        &self,
        v: &mut Json,
        numbers: &mut Option<impl Iterator<Item = &'s str>>,
        string: &impl Fn(&mut String) -> std::result::Result<(), Error>,
        error: &impl Fn(Fault) -> Error,
    ) -> std::result::Result<(), Error> {
        match v {
            Json::Object(entries) => {
                for (key, value) in entries.iter_mut() {
                    string(key)?;
                    self.normalize(value, numbers, string, error)?;
                }
                let mut seen = HashSet::new();
                match self.duplicates {
                    Duplicates::Retain => (),
                    Duplicates::Reject => {
                        if entries.iter().any(|(k, _)| !seen.insert(k.clone())) {
                            return Err(error((FOJS0003, "duplicate JSON key")));
                        }
                    }
                    policy => {
                        if policy == Duplicates::Last {
                            entries.reverse()
                        }
                        entries.retain(|(k, _)| seen.insert(k.clone()));
                        if policy == Duplicates::Last {
                            entries.reverse()
                        }
                    }
                }
            }
            Json::Array(members) => {
                for value in members {
                    self.normalize(value, numbers, string, error)?
                }
            }
            Json::Number(_, raw) => {
                if let Some(tokens) = numbers {
                    *raw = Some(
                        tokens
                            .next()
                            .ok_or_else(|| error((FOJS0001, "missing number token")))?
                            .into(),
                    )
                }
            }
            Json::String(s) => string(s)?,
            _ => (),
        }
        Ok(())
    }
}

// Serde has already validated the JSON grammar. Walk the number tokens in
// source order, skipping quoted text, before duplicate members are removed.
fn number_tokens(input: &str) -> impl Iterator<Item = &str> {
    let mut bytes = input.bytes().enumerate().peekable();
    std::iter::from_fn(move || {
        while let Some((start, b)) = bytes.next() {
            match b {
                b'"' => {
                    while let Some((_, c)) = bytes.next() {
                        match c {
                            b'\\' => {
                                bytes.next();
                            }
                            b'"' => break,
                            _ => (),
                        }
                    }
                }
                b'-' | b'0'..=b'9' => {
                    while bytes
                        .next_if(|(_, c)| {
                            matches!(c, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E')
                        })
                        .is_some()
                    {}
                    return Some(&input[start..bytes.peek().map_or(input.len(), |(i, _)| *i)]);
                }
                _ => (),
            }
        }
        None
    })
}

enum Json {
    Null,
    Bool(bool),
    Number(serde_json::Number, Option<String>),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}
impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_any(JsonVisitor)
    }
}
struct JsonVisitor;
impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> std::result::Result<Json, E> {
        Ok(Json::Null)
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Json, E> {
        Ok(Json::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Json, E> {
        Ok(Json::Number(v.into(), None))
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Json, E> {
        Ok(Json::Number(v.into(), None))
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Json, E> {
        serde_json::Number::from_f64(v)
            .map(|n| Json::Number(n, None))
            .ok_or_else(|| E::custom("non-finite number"))
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Json, E> {
        Ok(Json::String(v.to_owned()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Json, A::Error> {
        let mut values = Vec::new();
        while let Some(v) = a.next_element()? {
            values.push(v)
        }
        Ok(Json::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> std::result::Result<Json, A::Error> {
        let mut entries = Vec::new();
        while let Some(pair) = m.next_entry()? {
            entries.push(pair)
        }
        Ok(Json::Object(entries))
    }
}

const UNICODE_HEX_DIGITS: usize = 4;
const HEX_RADIX: u32 = 16;
const UNICODE_ESCAPE_LEN: usize = 6;
const SURROGATE_PAIR_ESCAPE_LEN: usize = 12;
const ESCAPE_TAIL_CHARS: usize = 5;

// serde_json requires Unicode scalar values. Handle UTF-16 escapes before
// decoding so a literal backslash can never be mistaken for a surrogate.
fn unicode_escapes(input: &str, preserve: bool) -> std::borrow::Cow<'_, str> {
    fn unit(s: &[u8]) -> Option<u16> {
        let hex = s.strip_prefix(b"\\u")?.get(..UNICODE_HEX_DIGITS)?;
        if !hex.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(hex).ok()?, HEX_RADIX).ok()
    }
    let bytes = input.as_bytes();
    let mut out = String::new();
    let (mut start, mut pos) = (0, 0);
    while pos < bytes.len() {
        if bytes[pos] != b'\\' {
            pos += 1;
            continue;
        }
        let (size, replacement) = match unit(&bytes[pos..]) {
            Some(0xd800..=0xdbff) if matches!(unit(&bytes[pos + UNICODE_ESCAPE_LEN..]), Some(0xdc00..=0xdfff)) => {
                pos += SURROGATE_PAIR_ESCAPE_LEN;
                continue;
            }
            Some(0xd800..=0xdfff) if preserve => {
                out.push_str(&input[start..pos]);
                out.push('\\');
                start = pos;
                pos += UNICODE_ESCAPE_LEN;
                continue;
            }
            Some(0xd800..=0xdfff) => (UNICODE_ESCAPE_LEN, "\u{fffd}"),
            // When preserving escapes, literal backslashes must remain doubled
            // while the unpaired code units above keep one backslash.
            Some(0x5c) if preserve => (UNICODE_ESCAPE_LEN, r"\\\\"),
            None if preserve && bytes.get(pos + 1) == Some(&b'\\') => (2, r"\\\\"),
            _ => {
                pos += 2;
                continue;
            }
        };
        out.push_str(&input[start..pos]);
        out.push_str(replacement);
        pos += size;
        start = pos;
    }
    if start == 0 {
        return input.into();
    }
    out.push_str(&input[start..]);
    out.into()
}

// With a callback, unicode_escapes preserves lone surrogates as six ASCII
// characters and doubles literal backslashes. Decode that distinction only
// after serde has validated the entire input, including all escape sequences.
fn substitute(
    s: &mut String,
    apply: impl Fn(String) -> std::result::Result<String, Error>,
) -> std::result::Result<(), Error> {
    if !s.contains('\\') && !s.contains(crate::import::invalid_xml_char) {
        return Ok(());
    }
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.next_if_eq(&'\\').is_none() {
            let escape = std::iter::once(c)
                .chain(chars.by_ref().take(ESCAPE_TAIL_CHARS))
                .collect();
            out.push_str(&apply(escape)?);
        } else if crate::import::invalid_xml_char(c) {
            out.push_str(&apply(format!("\\u{:04X}", c as u32))?);
        } else {
            out.push(c);
        }
    }
    *s = out;
    Ok(())
}

pub(in crate::query::functions) fn call<'a>(
    name: &str,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    namespaces: &Arc<Bindings>,
    (source, offset): (&str, usize),
) -> std::result::Result<Sequence<'a>, Error> {
    let error = |(code, msg): Fault| Error::new(source, offset, code, msg);
    if args[0].is_empty() {
        return Ok(vec![]);
    }
    let input = strings::string(&args[0]).map_err(error)?;
    let text = if name == "json-doc" {
        let uri = match resolve_uri(&input, ctx.base_uri.as_deref()) {
            Ok(uri) => uri,
            Err((FONS0005, _)) => input,
            Err(_) => return Err(error((FOUT1170, "invalid resource URI"))),
        };
        read_text(&ctx.resources, &uri, None).map_err(error)?
    } else {
        input.into()
    };
    let s = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let xml = name == "json-to-xml";
    let opts = Options::parse(xml, args.get(1), namespaces).map_err(error)?;
    let mut v: Json =
        serde_json::from_str(&unicode_escapes(s, opts.escape || opts.fallback.is_some()))
            .map_err(|_| error((FOJS0001, "invalid JSON")))?;
    let string = |s: &mut String| {
        if let Some(f) = &opts.fallback {
            substitute(s, |escape| {
                let result = f.invoke_checked(
                    vec![vec![Item::Atomic(Atomic::String(escape))]],
                    ctx.call_depth,
                    source,
                    offset,
                )?;
                strings::string(&result).map_err(error)
            })
        } else {
            opts.string(s);
            Ok(())
        }
    };
    opts.normalize(&mut v, &mut xml.then(|| number_tokens(s)), &string, &error)?;
    if xml {
        let mut b = DocumentBuilder::default();
        let bad = |_| error((FOJS0006, "cannot represent JSON as XML"));
        json_xml(&mut b, &v, None, opts.escape).map_err(bad)?;
        let node = Node::generated(b.finish().map_err(bad)?, 0).with_base(ctx.base_uri.clone());
        return Ok(vec![Item::Node(if opts.validate {
            validation::function_result(node).map_err(error)?
        } else {
            node
        })]);
    }
    Ok(json(&v))
}
fn json<'a>(v: &Json) -> Sequence<'a> {
    let item = match v {
        Json::Null => return vec![],
        Json::Bool(b) => Item::Atomic(Atomic::Boolean(*b)),
        Json::Number(n, _) => Item::Atomic(Atomic::Double(n.as_f64().unwrap_or(f64::NAN))),
        Json::String(s) => Item::Atomic(Atomic::String(s.clone())),
        Json::Array(a) => Item::Function(FunctionItem::array(a.iter().map(json).collect())),
        Json::Object(m) => Item::Function(FunctionItem::map(
            m.iter()
                .map(|(k, v)| (Atomic::String(k.clone()), json(v)))
                .collect(),
        )),
    };
    vec![item]
}
fn json_xml(
    b: &mut DocumentBuilder,
    v: &Json,
    key: Option<&str>,
    escape: bool,
) -> std::result::Result<(), BuildError> {
    let local = match v {
        Json::Object(_) => "map",
        Json::Array(_) => "array",
        Json::Bool(_) => "boolean",
        Json::Null => "null",
        Json::String(_) => "string",
        Json::Number(..) => "number",
    };
    b.start_element(Name {
        local,
        uri: FN,
        prefix: "",
    })?;
    if let Some(k) = key {
        b.attribute(Name::unqualified("key"), k)?;
        if escape && k.contains('\\') {
            b.attribute(Name::unqualified("escaped-key"), "true")?;
        }
    }
    match v {
        Json::Object(m) => {
            for (k, value) in m {
                json_xml(b, value, Some(k), escape)?
            }
        }
        Json::Array(a) => {
            for value in a {
                json_xml(b, value, None, escape)?
            }
        }
        Json::Null => (),
        Json::String(s) => {
            if escape && s.contains('\\') {
                b.attribute(Name::unqualified("escaped"), "true")?;
            }
            if !s.is_empty() {
                b.text(s)?;
            }
        }
        Json::Number(n, raw) => {
            if let Some(text) = raw.as_deref() {
                b.text(text)?;
            } else {
                b.text(&n.to_string())?;
            }
        }
        Json::Bool(v) => {
            b.text(if *v { "true" } else { "false" })?;
        }
    }
    b.end_element()
}
