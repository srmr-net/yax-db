//! Check primitive expectations independently of the XPath evaluator.
use super::*;
use yax_db::query::{Atomic, Decimal, Item};
use yax_db::{NodeKind, ValueKind};

fn type_matches(expected: &str, items: &[Item<'_>]) -> Option<bool> {
    // A trailing occurrence indicator can belong to the function result.
    // Parse the entire signature, including nested and parenthesized types.
    if expected.starts_with("map(")
        || expected.starts_with("array(")
        || expected.trim_start_matches('(').starts_with("function(")
            && !expected.starts_with("function(*)")
    {
        return yax_db::query::StaticContext::default()
            .matches_type(items, expected)
            .ok();
    }
    let (kind, size) = match expected.strip_suffix(['?', '+', '*']) {
        Some(k) => (
            k,
            match expected.as_bytes().last()? {
                b'?' => items.len() <= 1,
                b'+' => !items.is_empty(),
                _ => true,
            },
        ),
        None => (expected, items.len() == 1),
    };
    if let Some(local) = kind.strip_prefix("xs:") {
        // Keep the expectation hierarchy independent of the cast implementation.
        if local != "anyAtomicType" && parent_type(local).is_none() {
            return None;
        }
        return Some(
            size && items.iter().all(|item| {
                let Item::Atomic(value) = item else {
                    return false;
                };
                let mut actual = value.type_name();
                loop {
                    if actual == local {
                        return true;
                    }
                    let Some(parent) = parent_type(actual) else {
                        return false;
                    };
                    actual = parent
                }
            }),
        );
    }
    let check: fn(&Item<'_>) -> bool = match kind {
        "empty-sequence()" => return Some(items.is_empty()),
        "item()" => |_| true,
        "function(*)" => |i| matches!(i, Item::Function(_)),
        "node()" => |i| matches!(i, Item::Node(_)),
        "element()" => |i| matches!(i,Item::Node(n) if matches!(n.kind(),NodeKind::Element(_))),
        "attribute()" => {
            |i| matches!(i,Item::Node(n) if matches!(n.kind(),NodeKind::Value(ValueKind::Attribute(_))))
        }
        _ => return None,
    };
    Some(size && items.iter().all(check))
}

fn parent_type(local: &str) -> Option<&'static str> {
    Some(match local {
        "byte" => "short",
        "short" => "int",
        "int" => "long",
        "unsignedByte" => "unsignedShort",
        "unsignedShort" => "unsignedInt",
        "unsignedInt" => "unsignedLong",
        "positiveInteger" | "unsignedLong" => "nonNegativeInteger",
        "negativeInteger" => "nonPositiveInteger",
        "long" | "nonNegativeInteger" | "nonPositiveInteger" => "integer",
        "integer" => "decimal",
        "decimal" | "float" | "double" => "numeric",
        "ID" | "IDREF" | "ENTITY" => "NCName",
        "NCName" => "Name",
        "Name" | "NMTOKEN" | "language" => "token",
        "token" => "normalizedString",
        "normalizedString" => "string",
        "dateTimeStamp" => "dateTime",
        "dayTimeDuration" | "yearMonthDuration" => "duration",
        "numeric" | "string" | "dateTime" | "date" | "time" | "gYear" | "gDay" | "gMonth"
        | "gMonthDay" | "gYearMonth" | "duration" | "base64Binary" | "hexBinary" | "QName"
        | "boolean" | "anyURI" | "untypedAtomic" => "anyAtomicType",
        _ => return None,
    })
}

fn literal(s: &str) -> Option<Atomic> {
    match s.trim() {
        "true()" | "fn:true()" => Some(Atomic::Boolean(true)),
        "false()" | "fn:false()" => Some(Atomic::Boolean(false)),
        s if s.starts_with(['\'', '"']) => {
            let quote = &s[..1];
            let body = s[1..].strip_suffix(quote)?;
            let pair = quote.repeat(2);
            if body.replace(&pair, "").contains(quote) || body.contains('&') {
                return None;
            }
            Some(Atomic::String(body.replace(&pair, quote)))
        }
        s if s.contains(['e', 'E']) => s.parse().ok().map(Atomic::Double),
        s if s.contains('.') => Decimal::from_str_exact(s).ok().map(Atomic::Decimal),
        s => s.parse().ok().map(Atomic::Integer),
    }
}

fn equal(got: Atomic, expected: Atomic) -> bool {
    match (got.primitive().clone(), expected) {
        (Atomic::UntypedAtomic(x), Atomic::String(y)) => x == y,
        (Atomic::Integer(x), Atomic::Decimal(y)) | (Atomic::Decimal(y), Atomic::Integer(x)) => {
            Decimal::from(x) == y
        }
        (Atomic::Double(x), Atomic::Integer(y)) | (Atomic::Integer(y), Atomic::Double(x)) => {
            x == y as f64
        }
        (Atomic::Double(x), Atomic::Decimal(y)) | (Atomic::Decimal(y), Atomic::Double(x)) => {
            y.to_string().parse::<f64>() == Ok(x)
        }
        (x, y) => x == y,
    }
}

fn normalize(s: &str) -> String {
    s.split([' ', '\r', '\n', '\t'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn check(a: &Element, items: &[Item<'_>]) -> Check<bool> {
    let kind = a.name.as_str();
    let text = &a.text;
    let skip = || ("SKIP", format!("assertion {kind}"));
    Ok(match kind {
        "result" | "all-of" | "any-of" => {
            if a.children.is_empty() {
                return Err(skip());
            }
            let any = kind == "any-of";
            let mut unknown = None;
            for child in &a.children {
                match check(child, items) {
                    Ok(result) if result == any => return Ok(any),
                    Err(e) => unknown = Some(e),
                    _ => {}
                }
            }
            if let Some(e) = unknown {
                return Err(e);
            }
            !any
        }
        "not" if a.children.len() == 1 => !check(&a.children[0], items)?,
        "assert-true" | "assert-false" => {
            items == [Item::Atomic(Atomic::Boolean(kind == "assert-true"))]
        }
        "assert-empty" => items.is_empty(),
        "assert-count" => items.len() == text.trim().parse::<usize>().map_err(|_| skip())?,
        "assert-string-value" => {
            let value = items
                .iter()
                .map(Item::string_value)
                .collect::<Vec<_>>()
                .join(" ");
            if matches!(a.get("normalize-space"), "true" | "1") {
                normalize(&value) == normalize(text)
            } else {
                value == *text
            }
        }
        "assert-type" => type_matches(text.trim(), items).ok_or_else(skip)?,
        "assert-eq" => {
            let expected = literal(text).ok_or_else(skip)?;
            items.len() == 1 && items[0].atomize().is_ok_and(|a| equal(a, expected))
        }
        "assert-deep-eq" => {
            let s = text.trim();
            let s = s
                .strip_prefix('(')
                .and_then(|x| x.strip_suffix(')'))
                .unwrap_or(s);
            let expected = if s.is_empty() {
                vec![]
            } else if let Some(v) = literal(s) {
                vec![v]
            } else {
                s.split(',')
                    .map(literal)
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(skip)?
            };
            items.len() == expected.len()
                && items
                    .iter()
                    .zip(expected)
                    .all(|(got, want)| matches!(got,Item::Atomic(v) if equal(v.clone(),want)))
        }
        "error" => false,
        _ => return Err(skip()),
    })
}

pub fn matches_error(a: &Element, code: &str) -> bool {
    match a.name.as_str() {
        "error" => a.get("code") == "*" || a.get("code") == code,
        "any-of" => a.children.iter().any(|c| matches_error(c, code)),
        "result" | "all-of" => {
            !a.children.is_empty() && a.children.iter().all(|c| matches_error(c, code))
        }
        _ => false,
    }
}

#[test]
fn numeric_assertions_promote_decimals_to_double() {
    let decimal = literal("1.75").unwrap();
    assert!(equal(Atomic::Double(1.75), decimal.clone()));
    assert!(!equal(Atomic::Double(1.5), decimal));
}

#[test]
fn typed_assertions_distinguish_result_and_function_cardinality() {
    use yax_db::query::{DynamicContext, Query};
    let fs = Query::xpath("(count#1,count#1)")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap();
    assert_eq!(
        type_matches("function(item()*) as xs:integer+", &fs),
        Some(false)
    );
    assert_eq!(
        type_matches("(function(item()*) as xs:integer)+", &fs),
        Some(true)
    );
    assert_eq!(type_matches("function(xs:missing) as item()", &fs), None);
}
