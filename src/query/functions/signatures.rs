//! XPath 3.1 signatures of the named functions implemented by this engine.
use super::{QName, schema};
use crate::query::{ARRAY_NS, Arc, FN, FunctionItem, MAP_NS, MATH_NS, XS, parser, types};
use types::{
    ItemType,
    Occurrence::{Many, NonEmpty, One, Optional},
    SequenceType, Signature,
};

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
    SequenceType::Items(ItemType::Function(types::Category::Allowed), One)
}

pub(super) fn json_fallback() -> SequenceType {
    callback(vec![string()], string())
}

fn callback(params: Vec<SequenceType>, result: SequenceType) -> SequenceType {
    SequenceType::Items(
        ItemType::Typed(Arc::new(Signature {
            category: types::Category::Simple,
            params,
            result,
        })),
        One,
    )
}

// Keep arity validation and signature construction together. The parser
// checks arity without materializing parameters, even for concat#N.
type Build = fn(usize) -> (Vec<SequenceType>, SequenceType);

fn declaration(name: &str, n: usize) -> Option<(bool, Build)> {
    Some(match name {
        "put" => (matches!(n, 2 | 3), |_| {
            (
                vec![
                    node(One),
                    string(),
                    SequenceType::Items(
                        node_type(parser::Test::Element(
                            Some(QName {
                                uri: "http://www.w3.org/2010/xslt-xquery-serialization".into(),
                                local: "serialization-parameters".into(),
                            }),
                            None,
                            true,
                        )),
                        Optional,
                    ),
                ],
                SequenceType::Empty,
            )
        }),
        "true" | "false" => (n == 0, |_| (vec![], boolean())),
        "position" | "last" => (n == 0, |_| (vec![], int())),
        "default-collation" => (n == 0, |_| (vec![], string())),

        "QName" => (n == 2, |_| {
            (vec![opt_str(), string()], atomic("QName", One))
        }),
        "function-lookup" => (n == 2, |_| {
            (
                vec![atomic("QName", One), int()],
                SequenceType::Items(ItemType::Function(types::Category::Simple), Optional),
            )
        }),
        "for-each" => (n == 2, |_| {
            (vec![any(), callback(vec![item(One)], any())], any())
        }),
        "filter" => (n == 2, |_| {
            (vec![any(), callback(vec![item(One)], boolean())], any())
        }),
        "fold-left" => (n == THREE_ARGS, |_| {
            (
                vec![any(), any(), callback(vec![any(), item(One)], any())],
                any(),
            )
        }),
        "fold-right" => (n == THREE_ARGS, |_| {
            (
                vec![any(), any(), callback(vec![item(One), any()], any())],
                any(),
            )
        }),
        "for-each-pair" => (n == THREE_ARGS, |_| {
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
        "deep-equal" => ((2..=THREE_ARGS).contains(&n), |_| {
            (vec![any(), any(), string()], boolean())
        }),
        "concat" => (n >= 2, |n| (vec![atom(Optional); n], string())),
        "matches" => ((2..=THREE_ARGS).contains(&n), |_| {
            (vec![opt_str(), string(), string()], boolean())
        }),
        "analyze-string" => ((2..=THREE_ARGS).contains(&n), |_| {
            (
                vec![opt_str(), string(), string()],
                SequenceType::Items(
                    node_type(parser::Test::Element(
                        Some(QName {
                            uri: FN.into(),
                            local: "analyze-string-result".into(),
                        }),
                        None,
                        true,
                    )),
                    One,
                ),
            )
        }),
        "replace" => ((THREE_ARGS..=FOUR_ARGS).contains(&n), |_| {
            (vec![opt_str(), string(), string(), string()], string())
        }),
        "tokenize" => ((1..=THREE_ARGS).contains(&n), |_| {
            (vec![opt_str(), string(), string()], atomic("string", Many))
        }),
        "remove" => (n == 2, |_| (vec![any(), int()], any())),
        "insert-before" => (n == THREE_ARGS, |_| (vec![any(), int(), any()], any())),
        "subsequence" => ((2..=THREE_ARGS).contains(&n), |_| {
            (vec![any(), double(), double()], any())
        }),
        "substring" => ((2..=THREE_ARGS).contains(&n), |_| {
            (vec![opt_str(), double(), double()], string())
        }),
        "codepoint-equal" => (n == 2, |_| {
            (vec![opt_str(), opt_str()], atomic("boolean", Optional))
        }),
        "compare" => ((2..=THREE_ARGS).contains(&n), |_| {
            (
                vec![opt_str(), opt_str(), string()],
                atomic("integer", Optional),
            )
        }),
        "contains" | "starts-with" | "ends-with" => ((2..=THREE_ARGS).contains(&n), |_| {
            (vec![opt_str(), opt_str(), string()], boolean())
        }),
        "substring-before" | "substring-after" => ((2..=THREE_ARGS).contains(&n), |_| {
            (vec![opt_str(), opt_str(), string()], string())
        }),
        _ => return extended(name, n),
    })
}

// Static calls distinguish unsupported libraries from invalid arities.
// Dynamic lookup exposes only functions that can actually be called.
pub(in crate::query) fn key(name: &QName) -> std::borrow::Cow<'_, str> {
    let prefix = match name.uri.as_str() {
        MATH_NS => "math",
        MAP_NS => "map",
        ARRAY_NS => "array",
        _ => return (&name.local).into(),
    };
    format!("{prefix}:{}", name.local).into()
}

pub(in crate::query) fn available(name: &QName, arity: usize) -> Option<bool> {
    match name.uri.as_str() {
        FN | MATH_NS | MAP_NS | ARRAY_NS => declaration(&key(name), arity).map(|(valid, _)| valid),
        XS => Some(arity == 1 && schema::known(&name.local)),
        _ => Some(false),
    }
}

pub(in crate::query) fn named(name: &QName, n: usize) -> Signature {
    if name.uri == FN && matches!(name.local.as_str(), "current-merge-group" | "current-merge-key") {
        return Signature {
            category: types::Category::Simple,
            params: if n == 1 { vec![string()] } else { vec![] },
            result: if name.local == "current-merge-group" { any() } else { atom(Many) },
        };
    }
    if name.uri == FN && matches!(name.local.as_str(), "accumulator-before" | "accumulator-after") {
        return builtin("xslt:accumulator-before", n);
    }
    if name.uri == FN && name.local == "regex-group" {
        return builtin("xslt:regex-group", n);
    }
    if name.uri == FN && name.local == "key" {
        return builtin("xslt:key", n);
    }
    if name.uri == FN && n == 0 && matches!(name.local.as_str(), "current-output-uri" | "current-group" | "current-grouping-key") {
        return Signature {
            category: types::Category::Simple,
            params: vec![],
            result: match name.local.as_str() { "current-group" => any(), "current-output-uri" => opt("anyURI"), _ => atom(Many) },
        };
    }
    if name.uri == XS {
        let result = match name.local.as_str() {
            "IDREFS" => atomic("IDREF", Many),
            "ENTITIES" => atomic("ENTITY", Many),
            "NMTOKENS" => atomic("NMTOKEN", Many),
            t => atomic(t, Optional),
        };
        return Signature {
            category: types::Category::Simple,
            params: vec![atom(Optional)],
            result,
        };
    }
    builtin(&key(name), n)
}

pub(in crate::query) fn builtin(name: &str, n: usize) -> Signature {
    let (valid, build) = declaration(name, n).expect("validated built-in");
    debug_assert!(valid);
    let (mut params, result) = build(n);
    params.truncate(n);
    Signature {
        category: if name == "put" {
            types::Category::Required
        } else {
            types::Category::Simple
        },
        params,
        result,
    }
}

fn opt_double() -> SequenceType {
    atomic("double", Optional)
}
fn node_type(test: parser::Test) -> ItemType {
    ItemType::Node(Box::new(test), crate::query::default_schemas())
}
fn node(size: types::Occurrence) -> SequenceType {
    SequenceType::Items(node_type(parser::Test::Any), size)
}
fn element(size: types::Occurrence) -> SequenceType {
    SequenceType::Items(node_type(parser::Test::Element(None, None, true)), size)
}
fn doc(size: types::Occurrence) -> SequenceType {
    SequenceType::Items(node_type(parser::Test::Document(None)), size)
}
fn strings() -> SequenceType {
    atomic("string", Many)
}
fn uri() -> SequenceType {
    atomic("anyURI", Optional)
}
fn opt(t: &str) -> SequenceType {
    atomic(t, Optional)
}
fn map() -> SequenceType {
    SequenceType::Items(ItemType::Map, One)
}
fn generator() -> SequenceType {
    SequenceType::Items(
        ItemType::MapOf(
            Box::new(ItemType::Atomic("string".into())),
            Box::new(item(One)),
        ),
        One,
    )
}
fn array() -> SequenceType {
    SequenceType::Items(ItemType::Array, One)
}
pub(in crate::query) fn callable(f: &FunctionItem<'_>) -> Signature {
    let (params, result) = if f.map_data().is_some() {
        (vec![atom(One)], any())
    } else if f.as_array().is_some() {
        (vec![int()], any())
    } else if f.arity() == 0 {
        (vec![], generator())
    } else {
        (vec![any()], any())
    };
    Signature {
        category: types::Category::Simple,
        params,
        result,
    }
}
const THREE_ARGS: usize = 3;
const FOUR_ARGS: usize = 4;

pub(super) fn extended(name: &str, n: usize) -> Option<(bool, Build)> {
    Some(match name {
        "xslt:accumulator-before" | "xslt:accumulator-after" => (n == 1, |_| (vec![string()], any())),
        "xslt:regex-group" => (n == 1, |_| (vec![int()], string())),
        "xslt:key" => (matches!(n, 2 | 3), |_| {
            (vec![string(), atom(Many), node(One)], node(Many))
        }),
        "xslt:unparsed-entity-uri" => (n == 1, |_| (vec![string()], atomic("anyURI", One))),
        "xslt:unparsed-entity-public-id" => (n == 1, |_| (vec![string()], string())),
        "xslt:system-property" => (n == 1, |_| (vec![string()], string())),
        "xslt:element-available" => (n == 1, |_| (vec![string()], boolean())),
        "xslt:function-available" => (matches!(n, 1 | 2), |_| {
            (vec![string(), atomic("integer", One)], boolean())
        }),
        "error" => (n <= THREE_ARGS, |_| {
            (
                vec![atomic("QName", Optional), string(), any()],
                atomic("error", One),
            )
        }),
        "load-xquery-module" => (matches!(n, 1 | 2), |_| (vec![string(), map()], map())),
        "transform" => (n == 1, |_| (vec![map()], map())),
        "apply" => (n == 2, |_| (vec![function(), array()], any())),
        "random-number-generator" => (n <= 1, |_| (vec![atom(Optional)], generator())),
        "map:entry" => (n == 2, |_| (vec![atom(One), any()], map())),
        "map:merge" => (matches!(n, 1 | 2), |_| {
            (vec![SequenceType::Items(ItemType::Map, Many), map()], map())
        }),
        "map:get" => (n == 2, |_| (vec![map(), atom(One)], any())),
        "map:find" => (n == 2, |_| (vec![any(), atom(One)], array())),
        "map:contains" => (n == 2, |_| (vec![map(), atom(One)], boolean())),
        "map:put" => (n == THREE_ARGS, |_| (vec![map(), atom(One), any()], map())),
        "map:remove" => (n == 2, |_| (vec![map(), atom(Many)], map())),
        "map:keys" => (n == 1, |_| (vec![map()], atom(Many))),
        "map:size" => (n == 1, |_| (vec![map()], int())),
        "map:for-each" => (n == 2, |_| {
            (vec![map(), callback(vec![atom(One), any()], any())], any())
        }),
        "array:join" => (n == 1, |_| {
            (vec![SequenceType::Items(ItemType::Array, Many)], array())
        }),
        "array:flatten" => (n == 1, |_| (vec![any()], any())),
        "array:size" => (n == 1, |_| (vec![array()], int())),
        "array:get" => (n == 2, |_| (vec![array(), int()], any())),
        "array:head" => (n == 1, |_| (vec![array()], any())),
        "array:tail" | "array:reverse" => (n == 1, |_| (vec![array()], array())),
        "array:append" => (n == 2, |_| (vec![array(), any()], array())),
        "array:put" | "array:insert-before" => {
            (n == THREE_ARGS, |_| (vec![array(), int(), any()], array()))
        }
        "array:remove" => (n == 2, |_| {
            (vec![array(), atomic("integer", Many)], array())
        }),
        "array:subarray" => (matches!(n, 2 | 3), |_| {
            (vec![array(), int(), int()], array())
        }),
        "array:sort" => ((1..=THREE_ARGS).contains(&n), |_| {
            (
                vec![array(), opt_str(), callback(vec![any()], atom(Many))],
                array(),
            )
        }),
        "array:for-each" => (n == 2, |_| {
            (vec![array(), callback(vec![any()], any())], array())
        }),
        "array:filter" => (n == 2, |_| {
            (vec![array(), callback(vec![any()], boolean())], array())
        }),
        "array:for-each-pair" => (n == THREE_ARGS, |_| {
            (
                vec![array(), array(), callback(vec![any(), any()], any())],
                array(),
            )
        }),
        "array:fold-left" | "array:fold-right" => (n == THREE_ARGS, |_| {
            (
                vec![array(), any(), callback(vec![any(), any()], any())],
                any(),
            )
        }),
        "collation-key" => (matches!(n, 1 | 2), |_| {
            (vec![string(), string()], atomic("base64Binary", One))
        }),
        "parse-json" | "json-doc" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), map()], item(Optional))
        }),
        "xml-to-json" => (matches!(n, 1 | 2), |_| {
            (vec![node(Optional), map()], opt_str())
        }),
        "json-to-xml" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), map()], doc(Optional))
        }),
        "serialize" => (matches!(n, 1 | 2), |_| {
            (vec![any(), item(Optional)], string())
        }),
        "doc" => (n == 1, |_| (vec![opt_str()], doc(Optional))),
        "doc-available" => (n == 1, |_| (vec![opt_str()], boolean())),
        "collection" => (n <= 1, |_| (vec![opt_str()], any())),
        "uri-collection" => (n <= 1, |_| (vec![opt_str()], atomic("anyURI", Many))),
        "unparsed-text" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), string()], opt_str())
        }),
        "unparsed-text-lines" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), string()], strings())
        }),
        "unparsed-text-available" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), string()], boolean())
        }),
        "format-integer" => (matches!(n, 2 | 3), |_| {
            (vec![opt("integer"), string(), opt_str()], string())
        }),
        "format-number" => (matches!(n, 2 | 3), |_| {
            (vec![num(), string(), opt_str()], string())
        }),
        "format-date" => (matches!(n, 2 | 5), |_| {
            (
                vec![opt("date"), string(), opt_str(), opt_str(), opt_str()],
                opt_str(),
            )
        }),
        "format-dateTime" => (matches!(n, 2 | 5), |_| {
            (
                vec![opt("dateTime"), string(), opt_str(), opt_str(), opt_str()],
                opt_str(),
            )
        }),
        "format-time" => (matches!(n, 2 | 5), |_| {
            (
                vec![opt("time"), string(), opt_str(), opt_str(), opt_str()],
                opt_str(),
            )
        }),
        "math:pi" => (n == 0, |_| (vec![], double())),
        "math:atan2" => (n == 2, |_| (vec![double(), double()], double())),
        "math:pow" => (n == 2, |_| {
            (vec![opt_double(), atomic("numeric", One)], opt_double())
        }),
        "math:exp" | "math:exp10" | "math:log" | "math:log10" | "math:sqrt" | "math:sin"
        | "math:cos" | "math:tan" | "math:asin" | "math:acos" | "math:atan" => {
            (n == 1, |_| (vec![opt_double()], opt_double()))
        }
        "trace" => (matches!(n, 1 | 2), |_| (vec![any(), string()], any())),
        "unordered" => (n == 1, |_| (vec![any()], any())),
        "index-of" => (matches!(n, 2 | 3), |_| {
            (
                vec![atom(Many), atom(One), string()],
                atomic("integer", Many),
            )
        }),
        "contains-token" => (matches!(n, 2 | 3), |_| {
            (vec![strings(), string(), string()], boolean())
        }),
        "normalize-unicode" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), string()], string())
        }),
        "translate" => (n == THREE_ARGS, |_| (vec![opt_str(), string(), string()], string())),
        "encode-for-uri" | "iri-to-uri" | "escape-html-uri" => {
            (n == 1, |_| (vec![opt_str()], string()))
        }
        "resolve-uri" => (matches!(n, 1 | 2), |_| (vec![opt_str(), string()], uri())),
        "prefix-from-QName" | "local-name-from-QName" => {
            (n == 1, |_| (vec![opt("QName")], opt("NCName")))
        }
        "namespace-uri-from-QName" => (n == 1, |_| (vec![opt("QName")], uri())),
        "node-name" => (n <= 1, |_| (vec![node(Optional)], opt("QName"))),
        "name" | "local-name" | "generate-id" => (n <= 1, |_| (vec![node(Optional)], string())),
        "namespace-uri" => (n <= 1, |_| (vec![node(Optional)], atomic("anyURI", One))),
        "path" => (n <= 1, |_| (vec![node(Optional)], opt_str())),
        "root" => (n <= 1, |_| (vec![node(Optional)], node(Optional))),
        "has-children" => (n <= 1, |_| (vec![node(Optional)], boolean())),
        "nilled" => (n <= 1, |_| (vec![node(Optional)], opt("boolean"))),
        "document-uri" | "base-uri" => (n <= 1, |_| (vec![node(Optional)], uri())),
        "innermost" | "outermost" => (n == 1, |_| (vec![node(Many)], node(Many))),
        "id" | "element-with-id" => (matches!(n, 1 | 2), |_| {
            (vec![strings(), node(One)], element(Many))
        }),
        "idref" => (matches!(n, 1 | 2), |_| {
            (vec![strings(), node(One)], node(Many))
        }),
        "lang" => (matches!(n, 1 | 2), |_| {
            (vec![opt_str(), node(One)], boolean())
        }),
        "in-scope-prefixes" => (n == 1, |_| (vec![element(One)], strings())),
        "resolve-QName" => (n == 2, |_| (vec![opt_str(), element(One)], opt("QName"))),
        "namespace-uri-for-prefix" => (n == 2, |_| (vec![opt_str(), element(One)], uri())),
        "environment-variable" => (n == 1, |_| (vec![string()], opt_str())),
        "available-environment-variables" => (n == 0, |_| (vec![], strings())),
        "default-language" => (n == 0, |_| (vec![], atomic("language", One))),
        "parse-xml" | "parse-xml-fragment" => (n == 1, |_| (vec![opt_str()], doc(Optional))),
        "static-base-uri" => (n == 0, |_| (vec![], uri())),
        "sort" => (matches!(n, 1..=3), |_| {
            (
                vec![any(), opt_str(), callback(vec![item(One)], atom(Many))],
                any(),
            )
        }),
        "current-dateTime" => (n == 0, |_| (vec![], atomic("dateTime", One))),
        "current-time" => (n == 0, |_| (vec![], atomic("time", One))),
        "current-date" => (n == 0, |_| (vec![], atomic("date", One))),
        "implicit-timezone" => (n == 0, |_| (vec![], atomic("dayTimeDuration", One))),
        "dateTime" => (n == 2, |_| {
            (vec![opt("date"), opt("time")], opt("dateTime"))
        }),
        "parse-ietf-date" => (n == 1, |_| (vec![opt_str()], opt("dateTime"))),
        "adjust-date-to-timezone" => (matches!(n, 1 | 2), |_| {
            (vec![opt("date"), opt("dayTimeDuration")], opt("date"))
        }),
        "adjust-dateTime-to-timezone" => (matches!(n, 1 | 2), |_| {
            (
                vec![opt("dateTime"), opt("dayTimeDuration")],
                opt("dateTime"),
            )
        }),
        "adjust-time-to-timezone" => (matches!(n, 1 | 2), |_| {
            (vec![opt("time"), opt("dayTimeDuration")], opt("time"))
        }),
        "years-from-duration"
        | "months-from-duration"
        | "days-from-duration"
        | "hours-from-duration"
        | "minutes-from-duration" => (n == 1, |_| (vec![opt("duration")], opt("integer"))),
        "seconds-from-duration" => (n == 1, |_| (vec![opt("duration")], opt("decimal"))),
        "year-from-date" | "month-from-date" | "day-from-date" => {
            (n == 1, |_| (vec![opt("date")], opt("integer")))
        }
        "year-from-dateTime"
        | "month-from-dateTime"
        | "day-from-dateTime"
        | "hours-from-dateTime"
        | "minutes-from-dateTime" => (n == 1, |_| (vec![opt("dateTime")], opt("integer"))),
        "hours-from-time" | "minutes-from-time" => {
            (n == 1, |_| (vec![opt("time")], opt("integer")))
        }
        "seconds-from-dateTime" => (n == 1, |_| (vec![opt("dateTime")], opt("decimal"))),
        "seconds-from-time" => (n == 1, |_| (vec![opt("time")], opt("decimal"))),
        "timezone-from-dateTime" => (n == 1, |_| (vec![opt("dateTime")], opt("dayTimeDuration"))),
        "timezone-from-date" => (n == 1, |_| (vec![opt("date")], opt("dayTimeDuration"))),
        "timezone-from-time" => (n == 1, |_| (vec![opt("time")], opt("dayTimeDuration"))),
        _ => return None,
    })
}
