//! Check primitive expectations independently of the XPath evaluator.
use super::*;
mod expected;
mod xml;
use yax_db::query::{Atomic, BigInt, Decimal, Item, StaticContext};
use yax_db::{NodeKind, ValueKind};

fn type_matches(sc: &StaticContext, expected: &str, items: &[Item<'_>]) -> Option<bool> {
    // A trailing occurrence indicator can belong to the function result.
    // Parse the entire signature, including nested and parenthesized types.
    if expected.starts_with("element(")
        || expected.starts_with("map(")
        || expected.starts_with("array(")
        || expected.starts_with("document-node(element(")
        || expected.trim_start_matches('(').starts_with("function(")
            && !expected.starts_with("function(*)")
    {
        return sc.matches_type(items, expected).ok();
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
        "document-node()" => |i| matches!(i, Item::Node(n) if n.kind()==NodeKind::Document),
        "text()" => |i| matches!(i, Item::Node(n) if n.kind()==NodeKind::Value(ValueKind::Text)),
        "comment()" => {
            |i| matches!(i, Item::Node(n) if n.kind()==NodeKind::Value(ValueKind::Comment))
        }
        "node()" => |i| matches!(i, Item::Node(_)),
        "element()" => |i| matches!(i,Item::Node(n) if matches!(n.kind(),NodeKind::Element(_))),
        "attribute()" => {
            |i| matches!(i,Item::Node(n) if matches!(n.kind(),NodeKind::Value(ValueKind::Attribute(_))))
        }
        _ => return sc.matches_type(items, expected).ok(),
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
            if body.replace(&pair, "").contains(quote) {
                return None;
            }
            Some(Atomic::String(body.replace(&pair, quote)))
        }
        // Some boundary expectations spell a signed integer as a sum or
        // difference. Keep this check independent of the query evaluator.
        s if s.starts_with('(') && s.ends_with(')') => {
            let mut parts = s[1..s.len() - 1].split_whitespace();
            let x = parts.next()?.parse::<BigInt>().ok()?;
            let op = parts.next()?;
            let y = parts.next()?.parse::<BigInt>().ok()?;
            match (op, parts.next()) {
                ("+", None) => Some(Atomic::from_integer(x + y)),
                ("-", None) => Some(Atomic::from_integer(x - y)),
                _ => None,
            }
        }
        s if s.contains(['e', 'E']) => s.parse().ok().map(Atomic::Double),
        s if s.contains('.') => Decimal::from_str_exact(s).ok().map(Atomic::Decimal),
        s => Atomic::parse_integer(s),
    }
}

fn equal(got: Atomic, expected: Atomic) -> bool {
    // XPath promotes decimal and integer operands to float for xs:float
    // comparisons. The primitive representation alone loses this distinction.
    if got.type_name() == "float"
        && let Atomic::Double(x) = got.primitive()
    {
        match &expected {
            Atomic::Decimal(y) => return y.to_string().parse::<f32>() == Ok(*x as f32),
            Atomic::BigInteger(y) => return y.to_string().parse::<f32>() == Ok(*x as f32),
            Atomic::Integer(y) => return *y as f32 == *x as f32,
            _ => {}
        }
    }
    match (got.primitive().clone(), expected) {
        (Atomic::BigInteger(x), Atomic::Decimal(y))
        | (Atomic::Decimal(y), Atomic::BigInteger(x)) => x.to_string() == y.normalize().to_string(),
        (Atomic::BigInteger(x), Atomic::Double(y)) | (Atomic::Double(y), Atomic::BigInteger(x)) => {
            x.to_string().parse::<f64>() == Ok(y)
        }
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

pub(super) fn normalize(s: &str) -> String {
    s.split([' ', '\r', '\n', '\t'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn string_value(items: &[Item<'_>]) -> String {
    items
        .iter()
        .map(Item::string_value)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn needs_output(a: &Element) -> bool {
    matches!(
        a.name.as_str(),
        "serialization-matches" | "assert-serialization" | "assert-serialization-error"
    ) || a.children.iter().any(needs_output)
}

pub fn check<'a>(
    sc: &StaticContext,
    output: Option<std::result::Result<&str, &str>>,
    a: &Element,
    items: &[Item<'_>],
    load: &impl Fn(&str) -> Check<Vec<u8>>,
    evaluate: &mut impl FnMut(&str) -> Check<Vec<Item<'a>>>,
) -> Check<bool> {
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
                match check(sc, output, child, items, load, evaluate) {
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
        "not" if a.children.len() == 1 => {
            !check(sc, output, &a.children[0], items, load, evaluate)?
        }
        "assert-true" | "assert-false" => {
            items == [Item::Atomic(Atomic::Boolean(kind == "assert-true"))]
        }
        "assert-serialization-error" => {
            matches!(output,Some(Err(code)) if a.get("code")=="*" || a.get("code")==code)
        }
        "serialization-matches" | "assert-serialization" => {
            let Some(Ok(value)) = output else {
                return Err(("FAIL", format!("unexpected serialization error {output:?}")));
            };
            let file = a
                .attr("file")
                .map(|path| {
                    String::from_utf8(load(path)?)
                        .map_err(|_| ("SKIP", format!("unreadable resource {path}")))
                })
                .transpose()?;
            let expected = file.as_deref().unwrap_or(text);
            if kind == "serialization-matches" {
                regexml::Regex::xpath(expected, a.get("flags"))
                    .map_err(|_| ("SKIP", format!("invalid serialization regex {expected:?}")))?
                    .is_match(value)
            } else if matches!(a.get("normalize-space"), "true" | "1") {
                normalize(value) == normalize(expected)
            } else {
                value == expected
            }
        }
        "assert" => yax_db::query::effective_boolean(&evaluate(text)?)
            .ok_or_else(|| ("SKIP", "undefined effective boolean value in assert".into()))?,
        "assert-xml" if a.children.is_empty() => {
            let file = a
                .attr("file")
                .map(|path| {
                    yax_db::decode_xml(&load(path)?)
                        .map_err(|_| ("SKIP", format!("invalid XML encoding {path}")))
                })
                .transpose()?;
            xml::matches(
                items,
                file.as_deref().unwrap_or(text),
                matches!(a.get("ignore-prefixes"), "true" | "1"),
                matches!(a.get("normalize-space"), "true" | "1"),
            )?
        }
        "assert-empty" => items.is_empty(),
        "assert-count" => items.len() == text.trim().parse::<usize>().map_err(|_| skip())?,
        "assert-string-value" => {
            let value = string_value(items);
            if matches!(a.get("normalize-space"), "true" | "1") {
                normalize(&value) == normalize(text)
            } else {
                value == *text
            }
        }
        "assert-type" => type_matches(sc, text.trim(), items).ok_or_else(skip)?,
        "assert-eq" => {
            if let Some(expected) = literal(text) {
                items.len() == 1 && items[0].atomize().is_ok_and(|a| equal(a, expected))
            } else {
                items.len() == 1
                    && evaluate(&format!("$result eq ({text})"))?
                        == [Item::Atomic(Atomic::Boolean(true))]
            }
        }
        "assert-deep-eq" | "assert-permutation" => {
            // Check simple integer ranges without allocating the expected sequence.
            if kind == "assert-deep-eq"
                && let [lo, "to", hi] = text.split_whitespace().collect::<Vec<_>>().as_slice()
                && let (Ok(lo), Ok(hi)) = (lo.parse::<BigInt>(), hi.parse::<BigInt>())
            {
                let mut n = lo;
                for item in items {
                    let Item::Atomic(a) = item else {
                        return Ok(false);
                    };
                    if n > hi || !equal(a.clone(), Atomic::from_integer(n.clone())) {
                        return Ok(false);
                    }
                    n += 1;
                }
                return Ok(n > hi);
            }
            if let Some(expected) = expected::parse(text) {
                expected::matches(items, &expected, kind == "assert-permutation")
            } else if kind == "assert-deep-eq" {
                evaluate(&format!("deep-equal($result, ({text}))"))?
                    == [Item::Atomic(Atomic::Boolean(true))]
            } else {
                let expected = evaluate(text)?;
                let atoms = expected
                    .into_iter()
                    .map(|item| match item {
                        Item::Atomic(a) => Ok(expected::Expected::Atom(a.primitive().clone())),
                        _ => Err(skip()),
                    })
                    .collect::<Check<Vec<_>>>()?;
                expected::matches(items, &atoms, true)
            }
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
        type_matches(
            &StaticContext::default(),
            "function(item()*) as xs:integer+",
            &fs
        ),
        Some(false)
    );
    assert_eq!(
        type_matches(
            &StaticContext::default(),
            "(function(item()*) as xs:integer)+",
            &fs
        ),
        Some(true)
    );
    assert_eq!(
        type_matches(
            &StaticContext::default(),
            "function(xs:missing) as item()",
            &fs
        ),
        None
    );
}

#[test]
fn integer_expectations_cross_machine_boundaries() {
    assert_eq!(
        literal("(-9223372036854775807 - 1)"),
        Some(Atomic::Integer(i64::MIN))
    );
    assert_eq!(
        literal("(9223372036854775807 + 1)"),
        literal("9223372036854775808")
    );
    assert!(literal("(1 + 2 + 3)").is_none());
    assert!(!equal(
        literal("9223372036854775808").unwrap(),
        literal("9223372036854775809").unwrap()
    ));
}

#[test]
fn serialized_assertions_preserve_flags_errors_and_alternatives() {
    let result=catalog::parse(r#"<result><any-of><assert-serialization-error code="SERE0023"/><all-of><serialization-matches flags="i">^abc$</serialization-matches><assert-serialization file="value.txt"/></all-of></any-of></result>"#).unwrap();
    let test = |value| {
        check(
            &StaticContext::default(),
            Some(value),
            &result,
            &[],
            &|file| {
                assert_eq!(file, "value.txt");
                Ok("ABC".into())
            },
            &mut |_| unreachable!(),
        )
    };
    assert!(test(Ok("ABC")).unwrap());
    assert!(!test(Ok("abc")).unwrap());
    assert!(test(Err("SERE0023")).unwrap());
    assert!(test(Err("SEPM0016")).is_err());
}
