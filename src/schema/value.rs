//! Parse a simple value once, then check each restriction in its derivation.
use super::{HashMap, SchemaRegistry, TypeId, XSD, type_key};
use crate::atomic::{Atomic, schema_compare, schema_value};
use base64::{Engine, engine::general_purpose::STANDARD};

const SPACE: [char; 4] = [' ', '\r', '\t', '\n'];
type Ns = HashMap<String, String>;
type Result<T> = std::result::Result<T, String>;

pub(super) struct Value {
    pub(super) items: Vec<Atomic>,
    list: bool,
}
impl Value {
    pub fn equal(&self, other: &Self) -> bool {
        self.list==other.list && self.items.len()==other.items.len() && self.items.iter().zip(&other.items).all(|(a,b)|{
            schema_compare("eq",a,b) || matches!((a.primitive(),b.primitive()),(Atomic::Double(x),Atomic::Double(y)) if x.is_nan() && y.is_nan())
        })
    }
    fn length(&self) -> usize {
        if self.list {
            return self.items.len();
        }
        let v = &self.items[0];
        let s = v.string_value();
        match v.type_name() {
            "hexBinary" => s.len() / 2,
            "base64Binary" => STANDARD.decode(s).map_or(0, |b| b.len()),
            _ => s.chars().count(),
        }
    }
    fn digits(&self) -> (usize, usize) {
        let canonical = self.items[0].string_value();
        let digits = canonical.trim_start_matches('-');
        let fraction = digits.split_once('.').map_or(0, |(_, f)| f.len());
        (
            digits.replace('.', "").trim_start_matches('0').len().max(1),
            fraction,
        )
    }
}

fn normalize(s: &str, mode: &str) -> String {
    match mode {
        "preserve" => s.into(),
        "replace" => s.replace(['\r', '\t', '\n'], " "),
        _ => s
            .split(SPACE)
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

impl SchemaRegistry {
    const MAX_SIMPLE_TYPE_DEPTH: usize = 64;

    pub(super) fn value(&self, id: TypeId, text: &str, ns: &Ns) -> Result<Value> {
        self.parse_value(id, text, ns, 0)
    }
    fn parse_value(&self, mut id: TypeId, text: &str, ns: &Ns, depth: usize) -> Result<Value> {
        if depth > Self::MAX_SIMPLE_TYPE_DEPTH {
            return Err("simple type nesting limit".into());
        }
        let mut restrictions = Vec::new();
        let mut whitespace = None;
        let (ty, local) = loop {
            let ty = &self.types[id.0];
            let local = ty
                .name
                .as_ref()
                .filter(|q| q.uri == XSD)
                .map(|q| q.local.as_str());
            if local.is_some() || ty.list_item.is_some() || !ty.union_members.is_empty() {
                break (ty, local);
            }
            if whitespace.is_none() {
                whitespace = ty
                    .facets
                    .iter()
                    .find(|(k, _)| k == "whiteSpace")
                    .map(|(_, v)| v.as_str());
            }
            restrictions.push(ty);
            id = ty.inline_value.or(ty.base).ok_or("missing simple base")?;
        };
        let mode = whitespace.unwrap_or(match local {
            Some("string" | "anySimpleType") => "preserve",
            Some("normalizedString") => "replace",
            _ => "collapse",
        });
        let lexical = normalize(text, mode);
        let parse = |s: &str, bindings: &Ns| -> Result<Value> {
            let s = normalize(s, mode);
            if let Some(item) = ty.list_item {
                if local.is_some() && s.is_empty() {
                    return Err("empty built-in list".into());
                }
                let mut items = Vec::new();
                for word in s.split(' ').filter(|w| !w.is_empty()) {
                    let v = self.parse_value(item, word, bindings, depth + 1)?;
                    if v.list {
                        return Err("nested list".into());
                    }
                    items.extend(v.items);
                }
                return Ok(Value { items, list: true });
            }
            if !ty.union_members.is_empty() {
                return ty
                    .union_members
                    .iter()
                    .find_map(|&member| self.parse_value(member, &s, bindings, depth + 1).ok())
                    .ok_or_else(|| "no matching union member".into());
            }
            let kind = local.ok_or("unknown simple type")?;
            let atom = match kind {
                "anySimpleType" => Atomic::String(s),
                "anyType" | "anyAtomicType" => {
                    return Err(format!("expected a concrete simple type, found {kind}"));
                }
                "NOTATION" => {
                    let a = schema_value("QName", &s, bindings).ok_or("invalid NOTATION")?;
                    if !matches!(a.primitive(),Atomic::QName(q) if self.notations.contains_key(q)) {
                        return Err("undeclared notation".into());
                    }
                    a.restricted(vec!["NOTATION".into()].into())
                }
                _ => schema_value(kind, &s, bindings)
                    .ok_or_else(|| format!("invalid xs:{kind} lexical value"))?,
            };
            Ok(Value {
                items: vec![atom],
                list: false,
            })
        };
        let mut value = parse(text, ns)?;
        if !value.list && ty.union_members.is_empty() {
            let mut names: Vec<_> = restrictions
                .iter()
                .filter(|t| !t.complex)
                .filter_map(|t| t.name.as_ref().map(type_key))
                .collect();
            if local == Some("NOTATION") {
                names.push("NOTATION".into())
            }
            if !names.is_empty()
                && let Some(atom) = value.items.pop()
            {
                value.items.push(atom.restricted(names.into()));
            }
        }
        for restriction in restrictions.into_iter().rev() {
            // Alternatives within one restriction, conjunction across levels.
            let mut enumeration = None;
            let mut pattern = None;
            for ((key, bound), bindings) in
                restriction.facets.iter().zip(&restriction.facet_namespaces)
            {
                let number = || {
                    bound
                        .parse::<usize>()
                        .expect("checked during schema compilation")
                };
                let valid = match key.as_str() {
                    "whiteSpace" => true,
                    "length" => value.length() == number(),
                    "minLength" => value.length() >= number(),
                    "maxLength" => value.length() <= number(),
                    "totalDigits" => !value.list && value.digits().0 <= number(),
                    "fractionDigits" => !value.list && value.digits().1 <= number(),
                    "enumeration" => {
                        *enumeration.get_or_insert(false) |= value.equal(&parse(bound, bindings)?);
                        true
                    }
                    "pattern" => {
                        *pattern.get_or_insert(false) |= regexml::Regex::xsd(bound, "")
                            .map_err(|_| "invalid pattern")?
                            .is_full_match(&lexical);
                        true
                    }
                    k => {
                        let op = match k {
                            "minInclusive" => "ge",
                            "minExclusive" => "gt",
                            "maxInclusive" => "le",
                            "maxExclusive" => "lt",
                            _ => return Err(format!("unsupported facet {k}")),
                        };
                        let rhs = parse(bound, bindings)?;
                        !value.list
                            && !rhs.list
                            && schema_compare(op, &value.items[0], &rhs.items[0])
                    }
                };
                if !valid {
                    return Err(format!("{key} constraint {bound:?} failed"));
                }
            }
            if enumeration == Some(false) {
                return Err("enumeration constraint failed".into());
            }
            if pattern == Some(false) {
                return Err("pattern constraint failed".into());
            }
        }
        Ok(value)
    }
}

impl SchemaRegistry {
    pub(crate) fn simple_values(&self, id: TypeId, text: &str, ns: &Ns) -> Result<Vec<Atomic>> {
        self.value(id, text, ns).map(|v| v.items)
    }
}
