//! XPath 3.1 signatures of the named functions implemented by this engine.
use super::*;
use types::{ItemType, Occurrence::*, SequenceType, Signature};

fn atomic(name: &str, size: types::Occurrence) -> SequenceType {
    SequenceType::Items(ItemType::Atomic(name.into()), size)
}

fn any() -> SequenceType {
    SequenceType::any()
}
fn item(size: types::Occurrence) -> SequenceType {
    SequenceType::Items(ItemType::Any, size)
}
fn atom(size: types::Occurrence) -> SequenceType {
    atomic("anyAtomicType", size)
}
fn string() -> SequenceType {
    atomic("string", One)
}
fn opt_str() -> SequenceType {
    atomic("string", Optional)
}
fn int() -> SequenceType {
    atomic("integer", One)
}
fn double() -> SequenceType {
    atomic("double", One)
}
fn boolean() -> SequenceType {
    atomic("boolean", One)
}
fn num() -> SequenceType {
    atomic("numeric", Optional)
}
fn function() -> SequenceType {
    SequenceType::Items(ItemType::Function, One)
}

fn callback(params: Vec<SequenceType>, result: SequenceType) -> SequenceType {
    SequenceType::Items(ItemType::Typed(Arc::new(Signature { params, result })), One)
}

// Keep arity validation and signature construction together. The parser
// checks arity without materializing parameters, even for concat#N.
type Build = fn(usize) -> (Vec<SequenceType>, SequenceType);

fn declaration(name: &str, n: usize) -> Option<(bool, Build)> {
    Some(match name {
        "error" if n != 0 => return None,
        "true" | "false" => (n == 0, |_| (vec![], boolean())),
        "position" | "last" => (n == 0, |_| (vec![], int())),
        "default-collation" => (n == 0, |_| (vec![], string())),
        "error" => (n == 0, |_| (vec![], atomic("error", One))),
        "QName" => (n == 2, |_| {
            (vec![opt_str(), string()], atomic("QName", One))
        }),
        "function-lookup" => (n == 2, |_| {
            (
                vec![atomic("QName", One), int()],
                SequenceType::Items(ItemType::Function, Optional),
            )
        }),
        "for-each" => (n == 2, |_| {
            (vec![any(), callback(vec![item(One)], any())], any())
        }),
        "filter" => (n == 2, |_| {
            (vec![any(), callback(vec![item(One)], boolean())], any())
        }),
        "fold-left" => (n == 3, |_| {
            (
                vec![any(), any(), callback(vec![any(), item(One)], any())],
                any(),
            )
        }),
        "fold-right" => (n == 3, |_| {
            (
                vec![any(), any(), callback(vec![item(One), any()], any())],
                any(),
            )
        }),
        "for-each-pair" => (n == 3, |_| {
            (
                vec![any(), any(), callback(vec![item(One), item(One)], any())],
                any(),
            )
        }),
        "function-name" => (n == 1, |_| (vec![function()], atomic("QName", Optional))),
        "function-arity" => (n == 1, |_| (vec![function()], int())),
        "data" => (n <= 1, |_| (vec![any()], atom(Many))),
        "string" => (n <= 1, |_| (vec![item(Optional)], string())),
        "number" => (n <= 1, |_| (vec![atom(Optional)], double())),
        "string-length" => (n <= 1, |_| (vec![opt_str()], int())),
        "normalize-space" => (n <= 1, |_| (vec![opt_str()], string())),
        "upper-case" | "lower-case" => (n == 1, |_| (vec![opt_str()], string())),
        "count" => (n == 1, |_| (vec![any()], int())),
        "exists" | "empty" | "boolean" | "not" => (n == 1, |_| (vec![any()], boolean())),
        "head" | "zero-or-one" => (n == 1, |_| (vec![any()], item(Optional))),
        "one-or-more" => (n == 1, |_| (vec![any()], item(NonEmpty))),
        "exactly-one" => (n == 1, |_| (vec![any()], item(One))),
        "tail" | "reverse" => (n == 1, |_| (vec![any()], any())),
        "abs" | "ceiling" | "floor" => (n == 1, |_| (vec![num()], num())),
        "round" | "round-half-to-even" => ((1..=2).contains(&n), |_| (vec![num(), int()], num())),
        "avg" => (n == 1, |_| (vec![atom(Many)], atom(Optional))),
        "sum" if n == 1 => (true, |_| (vec![atom(Many)], atom(One))),
        "sum" => (n == 2, |_| {
            (vec![atom(Many), atom(Optional)], atom(Optional))
        }),
        "min" | "max" => ((1..=2).contains(&n), |_| {
            (vec![atom(Many), string()], atom(Optional))
        }),
        "string-to-codepoints" => (n == 1, |_| (vec![opt_str()], atomic("integer", Many))),
        "codepoints-to-string" => (n == 1, |_| (vec![atomic("integer", Many)], string())),
        "string-join" => ((1..=2).contains(&n), |_| {
            (vec![atom(Many), string()], string())
        }),
        "distinct-values" => ((1..=2).contains(&n), |_| {
            (vec![atom(Many), string()], atom(Many))
        }),
        "deep-equal" => ((2..=3).contains(&n), |_| {
            (vec![any(), any(), string()], boolean())
        }),
        "concat" => (n >= 2, |n| (vec![atom(Optional); n], string())),
        "matches" => ((2..=3).contains(&n), |_| {
            (vec![opt_str(), string(), string()], boolean())
        }),
        "analyze-string" => ((2..=3).contains(&n), |_| {
            (
                vec![opt_str(), string(), string()],
                SequenceType::Items(
                    ItemType::Node(Box::new(parser::Test::Element(
                        Some(QName {
                            uri: FN.into(),
                            local: "analyze-string-result".into(),
                        }),
                        None,
                        true,
                    ))),
                    One,
                ),
            )
        }),
        "replace" => ((3..=4).contains(&n), |_| {
            (vec![opt_str(), string(), string(), string()], string())
        }),
        "tokenize" => ((1..=3).contains(&n), |_| {
            (vec![opt_str(), string(), string()], atomic("string", Many))
        }),
        "remove" => (n == 2, |_| (vec![any(), int()], any())),
        "insert-before" => (n == 3, |_| (vec![any(), int(), any()], any())),
        "subsequence" => ((2..=3).contains(&n), |_| {
            (vec![any(), double(), double()], any())
        }),
        "substring" => ((2..=3).contains(&n), |_| {
            (vec![opt_str(), double(), double()], string())
        }),
        "codepoint-equal" => (n == 2, |_| {
            (vec![opt_str(), opt_str()], atomic("boolean", Optional))
        }),
        "compare" => ((2..=3).contains(&n), |_| {
            (
                vec![opt_str(), opt_str(), string()],
                atomic("integer", Optional),
            )
        }),
        "contains" | "starts-with" | "ends-with" => ((2..=3).contains(&n), |_| {
            (vec![opt_str(), opt_str(), string()], boolean())
        }),
        "substring-before" | "substring-after" => ((2..=3).contains(&n), |_| {
            (vec![opt_str(), opt_str(), string()], string())
        }),
        _ => return None,
    })
}

// Static calls distinguish unsupported libraries from invalid arities.
// Dynamic lookup exposes only functions that can actually be called.
pub(in crate::query) fn available(name: &QName, arity: usize) -> Option<bool> {
    match name.uri.as_str() {
        FN => declaration(&name.local, arity).map(|(valid, _)| valid),
        XS => Some(arity == 1 && schema::known(&name.local)),
        "http://www.w3.org/2005/xpath-functions/map"
        | "http://www.w3.org/2005/xpath-functions/array"
        | "http://www.w3.org/2005/xpath-functions/math" => None,
        _ => Some(false),
    }
}

pub(in crate::query) fn named(name: &QName, n: usize) -> Signature {
    if name.uri == XS {
        let result = match name.local.as_str() {
            "IDREFS" => atomic("IDREF", Many),
            "ENTITIES" => atomic("ENTITY", Many),
            "NMTOKENS" => atomic("NMTOKEN", Many),
            t => atomic(t, Optional),
        };
        return Signature {
            params: vec![atom(Optional)],
            result,
        };
    }
    builtin(&name.local, n)
}

pub(super) fn builtin(name: &str, n: usize) -> Signature {
    let (valid, build) = declaration(name, n).expect("validated built-in");
    debug_assert!(valid);
    let (mut params, result) = build(n);
    params.truncate(n);
    Signature { params, result }
}
