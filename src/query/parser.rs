use super::lexer::{Token, lex};
use super::{ARRAY_NS, Arc, Collation, CopyNamespaces, Error, ErrorCode, FN, HashMap, Language, MAP_NS, MATH_NS, OnceLock, STACK_GROW_SIZE, STACK_RED_ZONE, StaticContext, XS, functions, modules, resolve_eqname, schema, types, update, validation};
use super::ErrorCode::{FOAR0002, FONS0005, XPST0001, XPST0003, XPST0008, XPST0017, XPST0051, XPST0080, XPST0081, XPTY0004, XQST0031, XQST0032, XQST0033, XQST0034, XQST0038, XQST0039, XQST0045, XQST0046, XQST0047, XQST0048, XQST0049, XQST0052, XQST0055, XQST0057, XQST0058, XQST0059, XQST0060, XQST0065, XQST0066, XQST0067, XQST0068, XQST0069, XQST0070, XQST0076, XQST0079, XQST0087, XQST0088, XQST0089, XQST0094, XQST0099, XQST0103, XQST0104, XQST0106, XQST0108, XQST0109, XQST0110, XQST0111, XQST0113, XQST0116, XQST0123, XQST0125, XQST0134, XUST0003, XUST0028, XUST0032, XUST0033, XUST0034};
use crate::query::{Atomic, QName};
use rust_decimal::Decimal;
use crate::import::ncname;
pub(super) mod control;
pub(super) mod direct;

#[derive(Debug, Clone)]
pub(super) struct Expr {
    pub offset: usize,
    pub kind: Kind,
}
#[derive(Debug, Clone)]
pub(super) struct Inline {
    // Unannotated inline bodies can call functions resolved only at link time.
    pub updating: OnceLock<bool>,
    pub params: Vec<(QName, Option<types::SequenceType>)>,
    pub result: Option<types::SequenceType>,
    pub body: Expr,
}

impl Inline {
    pub fn is_updating(&self) -> bool {
        self.updating.get().copied().unwrap_or(false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnnotationSite {
    Declaration,
    Inline,
    Test,
}

#[derive(Debug, Clone)]
pub(super) struct Transform {
    // A transform-with binds its single copy to the focus, without a user-visible variable.
    pub bindings: Vec<(Option<QName>, Expr)>,
    pub modify: Expr,
    pub result: Expr,
}

#[derive(Debug, Clone)]
pub(super) enum Computed {
    Element(Expr, Expr, Vec<(String, String)>),
    Attribute(Expr, Expr),
    Pi(Expr, Expr),
    Namespace(Expr, Expr),
    Document(Expr),
    Text(Expr),
    Comment(Expr),
}

#[derive(Debug, Clone)]
pub(super) enum Kind {
    Transform(Arc<Transform>),
    Validate(validation::Mode, Box<Expr>),
    Update(usize, Arc<update::Primitive>),
    Literal(Atomic),
    StringConstructor(Vec<Expr>),
    Direct(Arc<direct::Constructor>),
    Computed(Arc<Computed>),
    Context,
    Variable(QName),
    ExternalDefault(QName, Box<Expr>),
    Sequence(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Array(Vec<Expr>, bool),
    // A missing key denotes ?*. Unary lookup uses Context as its input.
    Lookup(Box<Expr>, Option<Box<Expr>>),
    Control(Arc<control::Control>),
    If {
        condition: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
    },
    Quantified(bool, Arc<ForBinding>, Box<Expr>, Box<Expr>),
    Let(QName, Box<Expr>, Box<Expr>),
    For(Arc<ForBinding>, Box<Expr>, Box<Expr>),
    Flwor(Arc<[FlworStage]>, Arc<Expr>),
    Reference(QName, usize),
    Inline(Arc<Inline>),
    Invoke(Box<Expr>, Vec<Option<Expr>>),
    UpdatingInvoke(usize, Box<Expr>, Vec<Option<Expr>>),
    Call(String, Vec<Expr>),
    Type(types::Operator, Box<Expr>),
    Constructor(String, Box<Expr>),
    Path(Start, Vec<Step>),
    ComputedStep {
        input: Box<Expr>,
        step: Box<Expr>,
        intermediate: bool,
    },
    Filter(Box<Expr>, Vec<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Unary(bool, Box<Expr>),
}
#[derive(Debug, Clone)]
pub(super) enum Start {
    Root,
    Focus,
    Input(Box<Expr>),
}
#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Axis {
    Child,
    Attribute,
    SelfNode,
    Parent,
    Descendant,
    DescendantOrSelf,
    Ancestor,
    AncestorOrSelf,
    Following,
    FollowingSibling,
    Preceding,
    PrecedingSibling,
}
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Test {
    Any,
    Namespace,
    Text,
    Comment,
    Pi(Option<String>),
    Document(Option<Box<Test>>),
    Element(Option<QName>, Option<String>, bool),
    Alternatives(Vec<Test>),
    Attribute(Option<QName>, Option<String>),
    Name(QName),
    Wildcard {
        uri: Option<String>,
        local: Option<String>,
    },
}
#[derive(Debug, Clone)]
pub(super) struct Step {
    pub deep: bool,
    pub axis: Axis,
    pub test: Test,
    pub predicates: Vec<Expr>,
}
#[derive(Clone, Copy, PartialEq)]
enum TypeUse {
    Cast,
    Item,
    Annotation,
}

const PREC_OR: u8 = 1;
const PREC_AND: u8 = 2;
const PREC_COMPARE: u8 = 3;
const PREC_CONCAT: u8 = 4;
const PREC_RANGE: u8 = 5;
const PREC_ADDITIVE: u8 = 6;
const PREC_MULTIPLICATIVE: u8 = 7;
const PREC_UNION: u8 = 8;
const PREC_INTERSECT: u8 = 9;
const PREC_INSTANCE: u8 = 10;
const PREC_TREAT: u8 = 11;
const PREC_CASTABLE: u8 = 12;
const PREC_CAST: u8 = 13;
const TYPE_PRECEDENCE: std::ops::RangeInclusive<u8> = PREC_INSTANCE..=PREC_CAST;
const TRANSFORM_PRECEDENCE: u8 = 14;
const PREC_ARROW: u8 = 15;
const UNARY_PRECEDENCE: u8 = 16;
const PREC_MAP: u8 = 17;

const MAX_PARSE_DEPTH: usize = 64;
const MAX_MODULE_BINDINGS: usize = 64;
const MAX_OPERATOR_CHAIN: usize = 256;
const MAX_FLAT_LETS: usize = 256;
const DEFAULT_DECL_TOKENS: usize = 3;
const MODIFY_LOOKAHEAD: usize = 3;
const STRING_CONSTRUCTOR_DELIM_LEN: usize = 3;

fn precedence(s: &str) -> u8 {
    match s {
        "or" => PREC_OR,
        "and" => PREC_AND,
        "=" | "!=" | "<" | ">" | "<=" | ">=" | "eq" | "ne" | "lt" | "gt" | "le" | "ge" | "is"
        | "<<" | ">>" => PREC_COMPARE,
        "||" => PREC_CONCAT,
        "to" => PREC_RANGE,
        "+" | "-" => PREC_ADDITIVE,
        "*" | "div" | "idiv" | "mod" => PREC_MULTIPLICATIVE,
        "|" | "union" => PREC_UNION,
        "intersect" | "except" => PREC_INTERSECT,
        "instance" => PREC_INSTANCE,
        "treat" => PREC_TREAT,
        "castable" => PREC_CASTABLE,
        "cast" => PREC_CAST,
        "=>" => PREC_ARROW,
        "!" => PREC_MAP,
        _ => 0,
    }
}

#[derive(Debug, Clone)]
pub(super) struct FlworStage {
    pub bindings: Vec<Binding>,
    pub operation: TupleOperation,
}
#[derive(Debug, Clone)]
pub(super) enum TupleOperation {
    Emit,
    Order(Vec<OrderKey>),
    Group {
        keys: Vec<GroupKey>,
        members: Vec<QName>,
    },
}
#[derive(Debug, Clone)]
pub(super) struct GroupKey {
    pub name: QName,
    pub offset: usize,
    pub required: Option<types::SequenceType>,
    pub collation: Collation,
}
#[derive(Debug, Clone)]
pub(super) struct WindowBoundary {
    // Current item, position, previous item and next item, in grammar order.
    pub variables: [Option<QName>; 4],
    pub condition: Expr,
}
#[derive(Debug, Clone)]
pub(super) struct Window {
    pub name: QName,
    pub required: Option<types::SequenceType>,
    pub input: Expr,
    pub sliding: bool,
    pub start: WindowBoundary,
    pub end: Option<WindowBoundary>,
    pub only: bool,
}
#[derive(Debug, Clone)]
pub(super) enum Binding {
    Window(Arc<Window>),
    Count(QName),
    Where(Expr),
    Let(QName, Expr),
    For(Arc<ForBinding>, Expr),
}
#[derive(Debug, Clone)]
pub(super) struct ForBinding {
    pub name: QName,
    pub position: Option<QName>,
    pub allowing_empty: bool,
    pub required: Option<types::SequenceType>,
}
#[derive(Debug, Clone)]
pub(super) struct OrderKey {
    pub expr: Expr,
    pub descending: bool,
    pub empty_greatest: bool,
    pub collation: Collation,
}

#[derive(Debug)]
pub(super) struct PendingFunction {
    pub key: (QName, usize),
    pub offset: usize,
    pub direct: bool,
}

#[derive(Debug, Default)]
pub(super) struct Declarations {
    pub strip_types: bool,
    pub revalidation: update::Revalidation,
    pub updating: bool,
    pub has_updating_functions: bool,
    pub imports: Vec<modules::Import>,
    pub required_externals: Externals,
    pub external_names: std::collections::HashSet<QName>,
    pub private_functions: std::collections::HashSet<(QName, usize)>,
    pub private_variables: std::collections::HashSet<QName>,
    pub pending: Vec<PendingFunction>,
    pub updates: std::collections::BTreeSet<usize>,
    pub updating_calls: std::collections::HashSet<usize>,
    pub transforms: Vec<Arc<Transform>>,
    pub inlines: Vec<Arc<Inline>>,
    pub imported_functions: HashMap<(QName, usize), usize>,
    pub imported_variables: HashMap<QName, usize>,
    pub output: HashMap<String, String>,
    pub context_item: Option<ContextItem>,
    pub functions: HashMap<(QName, usize), Arc<Inline>>,
    pub globals: Vec<(QName, Expr)>,
}

#[derive(Debug, Clone)]
pub(super) struct ContextItem {
    pub offset: usize,
    pub required: types::SequenceType,
    pub external: bool,
    pub initializer: Option<Expr>,
}

fn reserved_function_name(s: &str) -> bool {
    matches!(
        s,
        "array"
            | "attribute"
            | "comment"
            | "document-node"
            | "element"
            | "empty-sequence"
            | "function"
            | "if"
            | "item"
            | "map"
            | "namespace-node"
            | "node"
            | "processing-instruction"
            | "schema-attribute"
            | "schema-element"
            | "switch"
            | "text"
            | "typeswitch"
    )
}

fn user_namespace(name: &QName) -> bool {
    !matches!(
        name.uri.as_str(),
        FN | XS
            | MAP_NS
            | ARRAY_NS
            | MATH_NS
            | "http://www.w3.org/XML/1998/namespace"
            | "http://www.w3.org/2001/XMLSchema-instance"
    )
}

pub(super) type Externals = Vec<(QName, usize)>;

pub(super) fn parse(
    source: &str,
    context: &StaticContext,
    language: Language,
    target: Option<&str>,
) -> Result<(Expr, StaticContext, Externals, Declarations), Error> {
    if language == Language::XQuery
        && let Some(offset) = source.find(crate::import::invalid_xml_char)
    {
        return Err(Error::new(
            source,
            offset,
            XPST0003,
            "illegal character in XQuery source",
        ));
    }
    let mut p = Parser::new(source, context, language)?;
    if language == Language::XQuery
        && p.peek() == "xquery"
        && (p.next_is("version") || p.next_is("encoding"))
    {
        p.pos += 1;
        if p.take("version") {
            let version = p.prolog_literal()?;
            if !matches!(version.as_str(), "1.0" | "3.0" | "3.1") {
                return Err(p.coded(XQST0031, "unsupported XQuery version"));
            }
        }
        if p.take("encoding") {
            // The API takes decoded Unicode, so only the encoding name's syntax applies.
            let name = p.prolog_literal()?;
            if !name.starts_with(|c: char| c.is_ascii_alphabetic())
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(p.coded(XQST0087, "invalid encoding name"));
            }
        }
        if !p.take(";") {
            return Err(p.coded(XPST0003, "expected ; after version declaration"));
        }
    }
    let mut compiled = context.clone();
    if language == Language::XQuery {
        compiled
            .namespaces
            .entry("output".into())
            .or_insert_with(|| "http://www.w3.org/2010/xslt-xquery-serialization".into());
        compiled
            .namespaces
            .entry("local".into())
            .or_insert_with(|| "http://www.w3.org/2005/xquery-local-functions".into());
    }
    let mut seen_function_namespace = false;
    let mut seen_base = false;
    let mut missing_schema = None;
    let mut imported_schemas = std::collections::HashSet::new();
    let mut seen_empty = false;
    let mut seen_copy = false;
    let mut seen_construction = false;
    let mut seen_revalidation = false;
    let mut seen_ordering = false;
    let mut declared = std::collections::HashSet::new();
    let mut seen_space = false;
    let mut seen_collation = false;
    let mut formats = Vec::new();
    let mut declarations = Declarations::default();
    let mut module_uri = None;
    let mut module_prefix = None;
    if target.is_some() {
        if !p.take("module") || !p.take("namespace") {
            return Err(p.coded(XQST0059, "expected a library module"));
        }
        module_prefix = Some(p.peek());
        let namespace = p.module_namespace(true, &mut compiled, &mut declared, None)?;
        module_uri = Some(namespace);
        p.require(";")?;
    } else if language == Language::XQuery && p.peek() == "module" && p.next_is("namespace") {
        return Err(p.coded(
            XPST0003,
            "a library module cannot be executed as a main query",
        ));
    }
    while language == Language::XQuery
        && (p.peek() == "declare"
            || p.peek() == "import" && (p.next_is("module") || p.next_is("schema")))
    {
        if p.take("import") {
            if p.take("schema") {
                if let Err(e) = p.schema_import(&mut compiled, &mut declared, &mut imported_schemas)
                {
                    if e.code != XQST0059 {
                        return Err(e);
                    }
                    missing_schema.get_or_insert(e);
                }
                continue;
            }
            let offset = p.tokens[p.pos - 1].start;
            p.require("module")?;
            let prefix = p.take("namespace");
            let namespace = p.module_namespace(
                prefix,
                &mut compiled,
                &mut declared,
                module_prefix.zip(module_uri.as_deref()),
            )?;
            if declarations
                .imports
                .iter()
                .any(|i| i.namespace == namespace)
            {
                return Err(p.coded(XQST0047, "duplicate module import"));
            }
            let mut locations = vec![];
            if p.take("at") {
                loop {
                    locations.push(p.module_literal()?);
                    if !p.take(",") {
                        break;
                    }
                }
            }
            p.require(";")?;
            declarations.imports.push(modules::Import {
                namespace,
                locations,
                offset,
            });
            continue;
        }
        if p.next_is("revalidation") {
            if seen_revalidation {
                return Err(p.coded(XUST0003, "duplicate revalidation declaration"));
            }
            seen_revalidation = true;
            p.pos += 2;
            declarations.revalidation = match p.peek() {
                "skip" => update::Revalidation::Skip,
                "strict" => update::Revalidation::Strict,
                "lax" => update::Revalidation::Lax,
                _ => return Err(p.coded(XPST0003, "expected revalidation mode")),
            };
            p.pos += 1;
            p.require(";")?;
            continue;
        }
        // Stable document order is also a
        // permitted implementation of unordered mode.
        if p.next_is("construction") || p.next_is("ordering") {
            let ordering = p.next_is("ordering");
            let (seen, duplicate, modes) = if ordering {
                (&mut seen_ordering, XQST0065, ["ordered", "unordered"])
            } else {
                (&mut seen_construction, XQST0067, ["preserve", "strip"])
            };
            if *seen {
                return Err(p.coded(duplicate, "duplicate mode declaration"));
            }
            *seen = true;
            p.pos += 2;
            if !modes.contains(&p.peek()) {
                return Err(p.coded(XPST0003, "invalid mode declaration"));
            }
            if !ordering {
                declarations.strip_types = p.peek() == "strip";
            }
            p.pos += 1;
            p.require(";")?;
            continue;
        }
        if p.next_is("decimal-format")
            || p.next_is("default")
                && p.tokens
                    .get(p.pos + 2)
                    .is_some_and(|t| t.text == "decimal-format")
        {
            let offset = p.tokens[p.pos].start;
            p.pos += 1;
            let default = p.take("default");
            p.require("decimal-format")?;
            let name = if default {
                None
            } else {
                let token = p.peek();
                if token.is_empty() {
                    return Err(p.coded(XPST0003, "expected decimal format name"));
                }
                let name = if let Some(eq) = token.strip_prefix("Q{") {
                    let (uri, local) = eq
                        .split_once('}')
                        .ok_or_else(|| p.coded(XPST0003, "invalid EQName"))?;
                    format!("Q{{{}}}{local}", p.expanded_uri(uri)?)
                } else {
                    token.to_owned()
                };
                p.pos += 1;
                Some(name)
            };
            let mut properties = Vec::new();
            while !p.take(";") {
                let key = p.peek();
                if !p.next_is("=") {
                    return Err(p.coded(XPST0003, "expected decimal format property assignment"));
                }
                p.pos += 2;
                let literal = p.peek();
                if !literal.starts_with(['\'', '"']) {
                    return Err(p.coded(XPST0003, "expected decimal format string literal"));
                }
                properties.push((key, p.string_literal(literal)?));
            }
            formats.push((offset, name, properties));
            continue;
        }
        if p.next_is("default") && p.tokens.get(p.pos + 2).is_some_and(|t| t.text == "order") {
            if seen_empty {
                return Err(p.coded(XQST0069, "duplicate default empty order"));
            }
            seen_empty = true;
            p.pos += DEFAULT_DECL_TOKENS;
            if !p.take("empty") {
                return Err(p.coded(XPST0003, "expected empty"));
            }
            compiled.empty_greatest = p.empty_order()?;
            p.require(";")?;
            continue;
        }
        if p.next_is("base-uri") {
            if seen_base {
                return Err(p.coded(XQST0032, "duplicate base URI"));
            }
            seen_base = true;
            p.pos += 2;
            let literal = p.peek();
            if !literal.starts_with(['\'', '"']) {
                return Err(p.coded(XPST0003, "expected base URI"));
            }
            let offset = p.tokens[p.pos].start;
            let uri = p.string_literal(literal)?;
            let resolved = functions::resolve_uri(&uri, context.base_uri.as_deref()).map_err(
                |(code, msg)| {
                    Error::new(
                        source,
                        offset,
                        if code == FONS0005 { XPST0001 } else { XQST0046 },
                        msg,
                    )
                },
            )?;
            compiled
                .set_base_uri(&resolved)
                .map_err(|_| Error::new(source, offset, XQST0046, "invalid base URI"))?;
            p.require(";")?;
            continue;
        }
        if p.next_is("boundary-space") {
            if seen_space {
                return Err(p.coded(XQST0068, "duplicate boundary-space declaration"));
            }
            seen_space = true;
            p.pos += 2;
            p.preserve_space = match p.peek() {
                "preserve" => true,
                "strip" => false,
                _ => return Err(p.coded(XPST0003, "expected preserve or strip")),
            };
            p.pos += 1;
            p.require(";")?;
            continue;
        }
        if p.next_is("copy-namespaces") {
            if seen_copy {
                return Err(p.coded(XQST0055, "duplicate copy-namespaces declaration"));
            }
            seen_copy = true;
            p.pos += 2;
            let preserve = match p.peek() {
                "preserve" => true,
                "no-preserve" => false,
                _ => return Err(p.coded(XPST0003, "expected preserve or no-preserve")),
            };
            p.pos += 1;
            if !p.take(",") {
                return Err(p.coded(XPST0003, "expected comma after preservation mode"));
            }
            let inherit = match p.peek() {
                "inherit" => true,
                "no-inherit" => false,
                _ => return Err(p.coded(XPST0003, "expected inherit or no-inherit")),
            };
            p.pos += 1;
            if !p.take(";") {
                return Err(p.coded(XPST0003, "expected semicolon after copy-namespaces"));
            }
            compiled.copy_namespaces = CopyNamespaces { preserve, inherit };
            continue;
        }
        if p.next_is("default")
            && p.tokens
                .get(p.pos + 2)
                .is_some_and(|t| t.text == "function")
        {
            if seen_function_namespace {
                return Err(p.coded(XQST0066, "duplicate default function namespace"));
            }
            seen_function_namespace = true;
            p.pos += DEFAULT_DECL_TOKENS;
            p.require("namespace")?;
            let literal = p.peek();
            if !literal.starts_with(['\'', '"']) {
                return Err(p.coded(XPST0003, "expected namespace URI"));
            }
            let uri = p.string_literal(literal)?;
            if !crate::storage::valid_declaration("", &uri) {
                return Err(p.coded(XQST0070, "reserved namespace binding"));
            }
            compiled.function_namespace = uri;
            p.require(";")?;
            continue;
        }
        if p.namespace_declaration(&mut compiled, &mut declared)? {
            continue;
        }
        if !p.declares_collation() {
            break;
        }
        if seen_collation {
            return Err(p.coded(XQST0038, "duplicate default collation"));
        }
        seen_collation = true;
        p.pos += DEFAULT_DECL_TOKENS;
        let literal = p.peek();
        if !literal.starts_with(['\'', '"']) {
            return Err(p.coded(XPST0003, "expected collation URI"));
        }
        let offset = p.tokens[p.pos].start;
        let uri = p.string_literal(literal)?;
        compiled.collation = Collation::resolve_at(&uri, compiled.base_uri.as_deref())
            .map_err(|_| Error::new(source, offset, XQST0038, "unknown default collation"))?;
        p.require(";")?;
    }
    // Prefixes may be declared later in the same prolog.
    let mut seen_formats = std::collections::HashSet::new();
    for (offset, name, properties) in formats {
        let invalid = |code| Error::new(source, offset, code, "invalid decimal format declaration");
        let name = name
            .as_deref()
            .map(|s| resolve_eqname(s, &compiled.namespaces))
            .transpose()
            .map_err(invalid)?;
        if !seen_formats.insert(name.clone()) {
            return Err(invalid(XQST0111));
        }
        let properties: Vec<_> = properties.iter().map(|(k, v)| (*k, v.as_str())).collect();
        compiled
            .install_decimal_format(name, &properties)
            .map_err(invalid)?;
    }
    let mut bindings = Vec::new();
    if language == Language::XQuery {
        if let Some(e) = missing_schema.take() {
            return Err(e);
        }
        p.context = &compiled;

        while p.peek() == "declare"
            && (p.next_is("context")
                || p.next_is("variable")
                || p.next_is("function")
                || p.next_is("updating")
                || p.next_is("option")
                || p.next_is("%"))
        {
            if p.next_is("context") {
                if declarations.context_item.is_some() {
                    return Err(p.coded(XQST0099, "duplicate context item declaration"));
                }
                let offset = p.tokens[p.pos].start;
                p.pos += 2;
                p.require("item")?;
                let item = if p.take("as") {
                    p.item_type()?
                } else {
                    types::ItemType::Any
                };
                let external = p.take("external");
                let initializer = if p.take(":=") {
                    Some(p.single()?)
                } else if external {
                    None
                } else {
                    return Err(p.coded(XPST0003, "expected context item initializer"));
                };
                if target.is_some() && initializer.is_some() {
                    return Err(p.coded(
                        XQST0113,
                        "library context item must be external without a default",
                    ));
                }
                p.require(";")?;
                declarations.context_item = Some(ContextItem {
                    offset,
                    external,
                    initializer,
                    required: types::SequenceType::Items(item, types::Occurrence::One),
                });
                continue;
            }
            if p.next_is("option") {
                p.pos += 2;
                let option = p.name("http://www.w3.org/2012/xquery")?;
                let literal = p.peek();
                if !literal.starts_with(['\'', '"']) {
                    return Err(p.coded(XPST0003, "expected output option string"));
                }
                let value = p.string_literal(literal)?;
                if option.uri != "http://www.w3.org/2010/xslt-xquery-serialization" {
                    if option.uri == "http://www.w3.org/2012/xquery" {
                        return Err(p.coded(XQST0123, "unknown standard option"));
                    }
                    // Implementation-specific options from other processors are ignored.
                    p.require(";")?;
                    continue;
                }
                if target.is_some() {
                    return Err(p.coded(XQST0108, "output options require a main module"));
                }
                if !functions::output_option(&option.local) {
                    return Err(p.coded(XQST0109, "unknown output option"));
                }
                if declarations.output.insert(option.local, value).is_some() {
                    return Err(p.coded(XQST0110, "duplicate output option"));
                }
                p.require(";")?;
                continue;
            }
            p.pos += 1;
            let (visibility, category) = p.annotations(AnnotationSite::Declaration)?;
            let private = visibility.unwrap_or(false);
            if p.take("function") {
                let offset = p.tokens[p.pos].start;
                if reserved_function_name(p.peek()) {
                    return Err(p.coded(XPST0003, "reserved function name"));
                }
                let name = p.name(&compiled.function_namespace)?;
                if !p.take("(") {
                    return Err(p.coded(XPST0003, "expected function parameter list"));
                }
                if name.uri.is_empty() {
                    return Err(Error::new(
                        source,
                        offset,
                        XQST0060,
                        "function requires a namespace",
                    ));
                }
                if !user_namespace(&name) {
                    return Err(Error::new(
                        source,
                        offset,
                        XQST0045,
                        "reserved function namespace",
                    ));
                }
                if module_uri.as_deref().is_some_and(|ns| ns != name.uri) {
                    return Err(p.coded(XQST0048, "function outside library namespace"));
                }
                let definition =
                    p.function_body(Some(category == Some(types::Category::Required)))?;
                if private {
                    declarations
                        .private_functions
                        .insert((name.clone(), definition.params.len()));
                }
                p.require(";")?;
                if definition.params.len() == 1 && p.context.schemas.constructor(&name)
                    || declarations
                        .functions
                        .insert((name, definition.params.len()), definition)
                        .is_some()
                {
                    return Err(Error::new(
                        source,
                        offset,
                        XQST0034,
                        "duplicate function name and arity",
                    ));
                }
                continue;
            }
            if bindings.len() >= MAX_MODULE_BINDINGS {
                return Err(p.error("variable declaration limit exceeded"));
            }
            if !p.take("variable") {
                return Err(p.coded(XPST0003, "expected function or variable"));
            }
            p.require("$")?;
            let name = p.name("")?;
            if module_uri.as_deref().is_some_and(|ns| ns != name.uri) {
                return Err(p.coded(XQST0048, "variable outside library namespace"));
            }
            if private {
                declarations.private_variables.insert(name.clone());
            }
            if p.scope.contains(&name) {
                return Err(p.coded(XQST0049, "duplicate variable declaration"));
            }
            let required = if p.take("as") {
                Some(p.sequence_type()?)
            } else {
                None
            };
            let external = p.take("external");
            if external {
                declarations.external_names.insert(name.clone());
            }
            let initialized = p.take(":=");
            let mut value = if initialized {
                let before = p.externals.len();
                let init = p.single()?;
                if let Some((_, offset)) = p.externals[before..].iter().find(|(n, _)| n == &name) {
                    return Err(Error::new(
                        source,
                        *offset,
                        XPST0008,
                        "variable outside its own scope",
                    ));
                }
                init
            } else if external {
                let offset = p.tokens[p.pos].start;
                declarations.required_externals.push((name.clone(), offset));
                Expr {
                    offset,
                    kind: Kind::Variable(name.clone()),
                }
            } else {
                return Err(p.coded(XPST0003, "expected initialized variable declaration"));
            };
            if external && initialized {
                value = Expr {
                    offset: value.offset,
                    kind: Kind::ExternalDefault(name.clone(), Box::new(value)),
                };
            }
            if let Some(target) = required {
                value = Expr {
                    offset: value.offset,
                    kind: Kind::Type(types::Operator::Declared(target), Box::new(value)),
                };
            }
            p.require(";")?;
            p.scope.push(name.clone());
            bindings.push((name, value));
        }
    }
    if language == Language::XQuery
        && p.peek() == "declare"
        && (p.next_is("namespace")
            || p.next_is("base-uri")
            || p.next_is("element")
            || p.next_is("default")
                && p.tokens
                    .get(p.pos + 2)
                    .is_some_and(|t| matches!(t.text, "element" | "function")))
    {
        return Err(p.coded(
            XPST0003,
            "invalid or misplaced namespace or base URI declaration",
        ));
    }
    let expr = if target.is_some() {
        if !p.peek().is_empty() {
            return Err(if matches!(p.peek(), "declare" | "import") {
                p.error("unsupported library declaration")
            } else {
                p.coded(XPST0003, "unexpected library query body")
            });
        }
        Expr {
            offset: 0,
            kind: Kind::Sequence(vec![]),
        }
    } else {
        p.sequence()?
    };
    if p.peek() != "" {
        if matches!(expr.kind, Kind::Type(..))
            && (p.peek() == "?" || p.tokens[p.pos - 1].text == "?")
        {
            return Err(p.coded(XPST0003, "parenthesize the type expression before lookup"));
        }
        if p.peek() == "declare" && language == Language::XQuery {
            return Err(p.coded(XPST0003, "declaration after query body"));
        }
        if language == Language::XQuery
            && p.pos == 1
            && matches!(p.tokens[0].text, "switch" | "typeswitch")
            && p.tokens[p.pos..].iter().any(|t| t.text == "case")
        {
            return Err(p.coded(XPST0003, "expected parenthesized switch operand"));
        }
        if p.language == Language::XQuery
            && p.pos > 0
            && matches!(p.tokens[p.pos - 1].text, "return" | "xquery")
        {
            return Err(p.coded(XPST0003, "misplaced query keyword"));
        }
        if matches!(p.peek(), ":" | "$" | "of" | "as") {
            return Err(p.coded(XPST0003, "unexpected token after expression"));
        }
        return Err(p.coded(XPST0003, "unexpected trailing input"));
    }
    if module_uri.as_deref() != target {
        return Err(p.coded(XQST0059, "library target namespace differs from import"));
    }
    // Calls may resolve to a later declaration or an imported updating
    // function. Classify result positions only after linking the whole graph.
    declarations.updates = p.updates;
    declarations.transforms = p.transforms;
    declarations.inlines = p.inlines;
    declarations.pending = p.pending;
    // Every global is in scope throughout its module, including in
    // earlier initializers. Local FLWOR bindings remain sequential.
    p.externals.retain(|(name, _)| !p.scope.contains(name));
    declarations.globals = bindings;
    let externals = p.externals;
    Ok((expr, compiled, externals, declarations))
}

struct Parser<'a, 'c> {
    updates: std::collections::BTreeSet<usize>,
    preserve_space: bool,
    constructors: direct::Constructors<'a>,
    scope: Vec<QName>,
    pending: Vec<PendingFunction>,
    transforms: Vec<Arc<Transform>>,
    inlines: Vec<Arc<Inline>>,
    externals: Externals,
    source: &'a str,
    tokens: Vec<Token<'a>>,
    pos: usize,
    context: &'c StaticContext,
    depth: usize,
    language: Language,
}
pub(super) fn parse_type(
    source: &str,
    context: &StaticContext,
) -> Result<types::SequenceType, Error> {
    let mut parser = Parser::new(source, context, Language::XQuery)?;
    let ty = parser.sequence_type()?;
    if !parser.peek().is_empty() {
        return Err(parser.coded(XPST0003, "unexpected token after sequence type"));
    }
    Ok(ty)
}

impl<'a, 'c> Parser<'a, 'c> {
    fn new(source: &'a str, context: &'c StaticContext, language: Language) -> Result<Self, Error> {
        let mut constructors = HashMap::new();
        Ok(Self {
            updates: Default::default(),
            preserve_space: false,
            source,
            tokens: lex(
                source,
                0,
                language == Language::XQuery,
                0,
                &mut constructors,
            )?,
            constructors,
            pos: 0,
            context,
            depth: 0,
            scope: vec![],
            pending: vec![],
            transforms: vec![],
            inlines: vec![],
            externals: vec![],
            language,
        })
    }

    fn peek(&self) -> &'a str {
        self.tokens[self.pos].text
    }
    fn next_is(&self, s: &str) -> bool {
        self.tokens.get(self.pos + 1).is_some_and(|t| t.text == s)
    }
    fn take(&mut self, s: &str) -> bool {
        if self.peek() != s {
            return false;
        }
        self.pos += 1;
        true
    }
    fn coded(&self, code: ErrorCode, msg: &str) -> Error {
        Error::new(self.source, self.tokens[self.pos].start, code, msg)
    }
    fn error(&self, msg: &str) -> Error {
        Error::at(self.source, self.tokens[self.pos].start, msg)
    }
    fn require(&mut self, s: &str) -> Result<(), Error> {
        if self.take(s) {
            Ok(())
        } else {
            Err(self.coded(XPST0003, &format!("expected {s}")))
        }
    }
    fn expanded_uri(&self, uri: &str) -> Result<String, Error> {
        let decoded;
        let uri = if self.language == Language::XQuery && uri.contains('&') {
            decoded = direct::decode_references(uri)
                .map_err(|code| self.coded(code, "invalid URI reference"))?;
            decoded.as_ref()
        } else {
            uri
        };
        let uri = uri.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        if uri == "http://www.w3.org/2000/xmlns/" {
            return Err(self.coded(XQST0070, "reserved namespace URI"));
        }
        Ok(uri)
    }
    fn name(&mut self, default: &str) -> Result<QName, Error> {
        let name = self.peek();
        if name.starts_with(':') {
            return Err(self.coded(XPST0003, "missing axis name"));
        }
        if let Some((uri, local)) = name.strip_prefix("Q{").and_then(|n| n.split_once('}')) {
            if local == "*" {
                return Err(self.coded(XPST0003, "wildcard is not a qualified name"));
            }
            let uri = self.expanded_uri(uri)?;
            self.pos += 1;
            return Ok(QName {
                uri,
                local: local.into(),
            });
        }
        let (uri, local) = if let Some((prefix, local)) = name.split_once(':') {
            let uri = self
                .context
                .namespaces
                .get(prefix)
                .ok_or_else(|| self.coded(XPST0081, "unknown namespace prefix"))?;
            (uri.as_str(), local)
        } else {
            (default, name)
        };
        if !ncname(local) {
            return Err(self.coded(XPST0003, "expected a qualified name"));
        }
        self.pos += 1;
        Ok(QName {
            uri: uri.into(),
            local: local.into(),
        })
    }
    fn sequence(&mut self) -> Result<Expr, Error> {
        let first = self.single()?;
        if self.peek() != "," {
            return Ok(first);
        }
        let offset = first.offset;
        let mut items = vec![first];
        while self.take(",") {
            items.push(self.single()?);
        }
        Ok(Expr {
            offset,
            kind: Kind::Sequence(items),
        })
    }
    fn update_expr(&mut self) -> Result<Expr, Error> {
        use update::{Placement, Primitive};
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.updates.insert(offset);
        let keyword = self.peek();
        self.pos += 1;
        let value = keyword == "replace" && self.take("value");
        if value {
            self.require("of")?;
        }
        if !matches!(keyword, "delete" | "insert") || !self.take("nodes") {
            self.require("node")?;
        }
        let first = self.single()?;
        let primitive = match keyword {
            "delete" => Primitive::Delete(first),
            "rename" => {
                self.require("as")?;
                Primitive::Rename(first, self.single()?)
            }
            "replace" => {
                self.require("with")?;
                Primitive::Replace(first, self.single()?, value)
            }
            _ => {
                let placement = if self.take("before") {
                    Placement::Before
                } else if self.take("after") {
                    Placement::After
                } else {
                    let placement = if self.take("as") {
                        if self.take("first") {
                            Placement::First
                        } else {
                            self.require("last")?;
                            Placement::Last
                        }
                    } else {
                        Placement::Into
                    };
                    self.require("into")?;
                    placement
                };
                Primitive::Insert(first, placement, self.single()?)
            }
        };
        self.depth -= 1;
        Ok(Expr {
            offset,
            kind: Kind::Update(offset, Arc::new(primitive)),
        })
    }
    fn transform(&mut self) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.pos += 1;
        let outer = self.scope.len();
        let mut bindings = vec![];
        loop {
            self.require("$")?;
            let name = self.name("")?;
            self.require(":=")?;
            // A bare document root can be followed directly by the clause
            // delimiter. Keep /modify and /modify/... usable as paths.
            let source = if self.peek() == "/"
                && self.next_is("modify")
                && self.tokens.get(self.pos + 2).is_some_and(|t| {
                    t.text == "("
                        || (ncname(t.text) && t.text != "modify" && precedence(t.text) == 0)
                        || self
                            .tokens
                            .get(self.pos + MODIFY_LOOKAHEAD)
                            .is_some_and(|next| {
                            next.text == "("
                                && t.text != "modify"
                                && (t.text.contains(':') || t.text.starts_with("Q{"))
                        })
                }) {
                self.pos += 1;
                Expr {
                    offset: self.tokens[self.pos - 1].start,
                    kind: Kind::Path(Start::Root, vec![]),
                }
            } else {
                self.single()?
            };
            self.scope.push(name.clone());
            bindings.push((Some(name), source));
            if !self.take(",") {
                break;
            }
        }
        self.require("modify")?;
        let modify = self.single()?;
        self.require("return")?;
        let result = self.single()?;
        self.scope.truncate(outer);
        self.depth -= 1;
        Ok(self.register_transform(
            offset,
            Transform {
                bindings,
                modify,
                result,
            },
        ))
    }

    fn register_transform(&mut self, offset: usize, transform: Transform) -> Expr {
        let transform = Arc::new(transform);
        self.transforms.push(transform.clone());
        Expr {
            offset,
            kind: Kind::Transform(transform),
        }
    }

    fn transform_with(&mut self, source: Expr, offset: usize) -> Result<Expr, Error> {
        self.require("with")?;
        let modify = self.enclosed()?;
        let result = Expr {
            offset,
            kind: Kind::Context,
        };
        Ok(self.register_transform(
            offset,
            Transform {
                bindings: vec![(None, source)],
                modify,
                result,
            },
        ))
    }
    fn updating_invoke(&mut self) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.pos += 2;
        let start = self.tokens[self.pos].start;
        let call = self.postfix()?;
        self.depth -= 1;
        // A named call is itself a primary expression. Require a separate
        // argument list for the dynamic invocation, e.g. local:make()($n).
        if call.offset == start {
            return Err(self.coded(XPST0003, "expected dynamic argument list"));
        }
        let Kind::Invoke(target, args) = call.kind else {
            return Err(self.coded(XPST0003, "expected a dynamic call after invoke updating"));
        };
        if args.iter().any(Option::is_none) {
            return Err(self.coded(XPST0003, "updating invocation cannot contain placeholders"));
        }
        self.updates.insert(offset);
        Ok(Expr {
            offset,
            kind: Kind::UpdatingInvoke(offset, target, args),
        })
    }
    fn single(&mut self) -> Result<Expr, Error> {
        if self.language == Language::XQuery && self.peek() == "invoke" && self.next_is("updating")
        {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                self.updating_invoke()
            });
        }
        if self.language == Language::XQuery && self.peek() == "copy" && self.next_is("$") {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.transform());
        }
        if self.language == Language::XQuery
            && match self.peek() {
                "insert" | "delete" => self.next_is("node") || self.next_is("nodes"),
                "rename" => self.next_is("node"),
                "replace" => self.next_is("node") || self.next_is("value"),
                _ => false,
            }
        {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.update_expr());
        }
        if self.language == Language::XQuery
            && match self.peek() {
                "switch" | "typeswitch" => self.next_is("("),
                "try" => self.next_is("{"),
                _ => false,
            }
        {
            return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.control());
        }
        // IfExpr is an ExprSingle. Only the condition admits an unparenthesized
        // sequence, so a comma after the else branch belongs to the caller.
        if self.peek() != "if" {
            return self.binary(1);
        }
        if !self.next_is("(") {
            // A bare "if" can also be the first step of a path.
            let expr = self.binary(1)?;
            if self.peek() == "then" {
                return Err(Error::new(
                    self.source,
                    expr.offset,
                    XPST0003,
                    "expected parentheses around condition",
                ));
            }
            return Ok(expr);
        }
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.pos += 2;
        let condition = Box::new(self.sequence()?);
        if self.peek() == "then" {
            return Err(self.coded(XPST0003, "expected ) after condition"));
        }
        self.require(")")?;
        if !self.take("then") {
            return Err(self.coded(XPST0003, "expected then after condition"));
        }
        let then_branch = Box::new(self.single()?);
        if !self.take("else") {
            return Err(self.coded(XPST0003, "expected else after then branch"));
        }
        let else_branch = Box::new(self.single()?);
        self.depth -= 1;
        Ok(Expr {
            offset,
            kind: Kind::If {
                condition,
                then_branch,
                else_branch,
            },
        })
    }
    fn binary(&mut self, min: u8) -> Result<Expr, Error> {
        // Debug builds can exhaust a small worker stack before reaching the nesting guard.
        stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || self.binary_inner(min))
    }
    fn binary_inner(&mut self, min: u8) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        let s = self.peek();
        let mut expr = if matches!(s, "+" | "-") {
            self.pos += 1;
            Expr {
                offset,
                kind: Kind::Unary(s == "-", Box::new(self.binary(UNARY_PRECEDENCE)?)),
            }
        } else {
            let mut base = self.postfix()?;
            // A computed step ends the current axis path. Continue parsing
            // from its result when another slash follows.
            let mut paths = 0;
            while matches!(self.peek(), "/" | "//") {
                if paths >= MAX_PARSE_DEPTH {
                    return Err(self.error("path expression nesting limit exceeded"));
                }
                paths += 1;
                base = Expr {
                    offset,
                    kind: self.path(Start::Input(Box::new(base)))?,
                };
            }
            base
        };
        let mut previous = 0;
        let mut count = 0;
        let mut recursive_ops = 0;
        loop {
            let op = self.tokens[self.pos];
            let prec = if self.language == Language::XQuery
                && op.text == "transform"
                && self.next_is("with")
            {
                TRANSFORM_PRECEDENCE
            } else {
                precedence(op.text)
            };
            if prec < min {
                break;
            }
            // Type operators take a type on the right, not an expression.
            // They may only chain in descending precedence order.
            if (previous == prec && matches!(prec, 3 | 5))
                || ((TYPE_PRECEDENCE.contains(&previous) || previous == TRANSFORM_PRECEDENCE)
                    && prec >= previous)
                || (previous == precedence("=>") && prec > previous)
            {
                return Err(self.coded(XPST0003, "operator requires parentheses"));
            }
            count += 1;
            recursive_ops += usize::from(!matches!(op.text, "+" | "-"));
            if count > MAX_OPERATOR_CHAIN || recursive_ops > MAX_PARSE_DEPTH {
                return Err(self.error("operator chain too long"));
            }
            previous = prec;
            self.pos += 1;
            if prec == TRANSFORM_PRECEDENCE {
                expr = self.transform_with(expr, op.start)?;
                continue;
            }
            if op.text == "=>" {
                // Arrow calls pass the complete left sequence as argument one.
                let start = self.tokens[self.pos].start;
                let dynamic = matches!(self.peek(), "$" | "(");
                let mut kind = if dynamic {
                    self.primary(self.peek())?
                } else {
                    Kind::Reference(self.name(&self.context.function_namespace)?, 0)
                };
                let mut args = self.arguments()?;
                args.insert(0, Some(expr));
                if let Kind::Reference(name, arity) = &mut kind {
                    *arity = args.len();
                    self.validate_function(
                        name,
                        *arity,
                        start,
                        !dynamic && args.iter().all(Option::is_some),
                    )?;
                }
                expr = Expr {
                    offset: op.start,
                    kind: Kind::Invoke(
                        Box::new(Expr {
                            offset: start,
                            kind,
                        }),
                        args,
                    ),
                };
                continue;
            }
            if TYPE_PRECEDENCE.contains(&prec) {
                let operator = self.type_operator(op.text)?;
                expr = Expr {
                    offset: op.start,
                    kind: Kind::Type(operator, Box::new(expr)),
                };
                continue;
            }
            let rhs = self.binary(prec + 1)?;
            expr = Expr {
                offset: op.start,
                kind: Kind::Binary(op.text.into(), Box::new(expr), Box::new(rhs)),
            };
        }
        self.depth -= 1;
        Ok(expr)
    }
    fn postfix(&mut self) -> Result<Expr, Error> {
        let offset = self.tokens[self.pos].start;
        let s = self.peek();
        let kind = self.primary(s)?;
        let mut base = Expr { offset, kind };
        let mut postfixes = 0;
        while matches!(self.peek(), "[" | "(" | "?") {
            postfixes += 1;
            if self.depth + postfixes > MAX_PARSE_DEPTH {
                return Err(self.error("postfix nesting limit exceeded"));
            }
            let offset = self.tokens[self.pos].start;
            let kind = if self.take("?") {
                self.lookup(base)?
            } else if self.peek() == "(" {
                Kind::Invoke(Box::new(base), self.arguments()?)
            } else {
                Kind::Filter(Box::new(base), self.predicates()?)
            };
            base = Expr { offset, kind };
        }
        Ok(base)
    }
    fn predicates(&mut self) -> Result<Vec<Expr>, Error> {
        let mut list = vec![];
        while self.take("[") {
            list.push(self.sequence()?);
            self.require("]")?;
        }
        Ok(list)
    }
    fn string_literal(&mut self, s: &str) -> Result<String, Error> {
        let q = &s[..1];
        let mut value = s[1..s.len() - 1].replace(&q.repeat(2), q);
        if self.language == Language::XQuery {
            // Normalize physical line endings before expanding references so
            // an explicit carriage return (&#13;) survives unchanged.
            if value.contains('\r') {
                value = value.replace("\r\n", "\n").replace('\r', "\n");
            }
            if value.contains('&') {
                value = direct::decode_references(&value)
                    .map_err(|code| self.coded(code, "invalid XQuery character reference"))?
                    .into_owned();
            }
        }
        self.pos += 1;
        Ok(value)
    }
    fn prolog_literal(&mut self) -> Result<String, Error> {
        let token = self.peek();
        if !token.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected a string literal"));
        }
        self.string_literal(token)
    }
    fn module_literal(&mut self) -> Result<String, Error> {
        let token = self.peek();
        if !token.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected module URI literal"));
        }
        Ok(self
            .string_literal(token)?
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" "))
    }

    fn schema_import(
        &mut self,
        context: &mut StaticContext,
        declared: &mut std::collections::HashSet<&'a str>,
        imports: &mut std::collections::HashSet<String>,
    ) -> Result<(), Error> {
        let prefix = if self.take("namespace") {
            let prefix = self.peek();
            if !ncname(prefix) {
                return Err(self.coded(XPST0003, "expected schema namespace prefix"));
            }
            self.pos += 1;
            self.require("=")?;
            Some(prefix)
        } else {
            if self.take("default") {
                self.require("element")?;
                self.require("namespace")?;
                Some("")
            } else {
                None
            }
        };
        let uri = self.schema_uri()?;
        if prefix.is_some_and(|p| !p.is_empty()) && uri.is_empty() {
            return Err(self.coded(XQST0057, "empty prefixed schema namespace"));
        }
        if matches!(prefix, Some("xml" | "xmlns"))
            || !crate::storage::valid_declaration(prefix.unwrap_or(""), &uri)
        {
            return Err(self.coded(XQST0070, "reserved schema namespace binding"));
        }
        let mut locations = vec![];
        if self.take("at") {
            loop {
                locations.push(self.schema_uri()?);
                if !self.take(",") {
                    break;
                }
            }
        }
        self.require(";")?;
        if !imports.insert(uri.clone()) {
            return Err(self.coded(XQST0058, "duplicate schema import"));
        }
        if let Some(prefix) = prefix {
            if !declared.insert(prefix) {
                return Err(self.coded(
                    if prefix.is_empty() {
                        XQST0066
                    } else {
                        XQST0033
                    },
                    "duplicate namespace declaration",
                ));
            }
            context.namespace(prefix, &uri);
        }
        context
            .import_schema(&uri, &locations)
            .map_err(|m| self.coded(XQST0059, &m))
    }

    fn schema_uri(&mut self) -> Result<String, Error> {
        let offset = self.tokens[self.pos].start;
        let uri = self.module_literal()?;
        iri_string::types::IriReferenceStr::new(&uri)
            .map_err(|_| Error::new(self.source, offset, XQST0046, "invalid schema URI"))?;
        Ok(uri)
    }

    fn module_namespace(
        &mut self,
        prefixed: bool,
        context: &mut StaticContext,
        declared: &mut std::collections::HashSet<&'a str>,
        module_binding: Option<(&str, &str)>,
    ) -> Result<String, Error> {
        let prefix = if prefixed {
            let prefix = self.peek();
            if !ncname(prefix) {
                return Err(self.coded(XPST0003, "expected module prefix"));
            }
            self.pos += 1;
            if !self.take("=") {
                return Err(self.coded(XPST0003, "expected = after module prefix"));
            }
            Some(prefix)
        } else {
            None
        };
        let uri = self.module_literal()?;
        if uri.is_empty() {
            return Err(self.coded(XQST0088, "empty module namespace"));
        }
        if let Some(prefix) = prefix {
            if matches!(prefix, "xml" | "xmlns") || !crate::storage::valid_declaration(prefix, &uri)
            {
                return Err(self.coded(XQST0070, "reserved module namespace binding"));
            }
            // A module import may repeat the library declaration's own binding.
            if !declared.insert(prefix) && module_binding != Some((prefix, uri.as_str())) {
                return Err(self.coded(XQST0033, "duplicate namespace declaration"));
            }
            context.namespace(prefix, &uri);
        }
        Ok(uri)
    }

    fn namespace_declaration(
        &mut self,
        context: &mut StaticContext,
        declared: &mut std::collections::HashSet<&'a str>,
    ) -> Result<bool, Error> {
        let prefix = if self.next_is("namespace") {
            self.pos += 2;
            let prefix = self.peek();
            if !ncname(prefix) {
                return Err(self.coded(XPST0003, "expected namespace prefix"));
            }
            self.pos += 1;
            if !self.take("=") {
                return Err(self.coded(XPST0003, "expected = in namespace declaration"));
            }
            prefix
        } else if self.next_is("default")
            && self
                .tokens
                .get(self.pos + 2)
                .is_some_and(|t| t.text == "element")
        {
            self.pos += DEFAULT_DECL_TOKENS;
            self.require("namespace")?;
            ""
        } else {
            return Ok(false);
        };
        if !declared.insert(prefix) {
            return Err(self.coded(
                if prefix.is_empty() {
                    XQST0066
                } else {
                    XQST0033
                },
                "duplicate namespace declaration",
            ));
        }
        let literal = self.peek();
        if !literal.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected namespace URI"));
        }
        let uri = self.string_literal(literal)?;
        if matches!(prefix, "xml" | "xmlns") {
            return Err(self.coded(XQST0070, "reserved namespace prefix"));
        }
        if !prefix.is_empty() && uri.is_empty() {
            // Prolog declarations can unbind predefined prefixes. Keep the
            // declaration in the duplicate check even after removing it.
            context.namespaces.remove(prefix);
        } else {
            if !crate::storage::valid_declaration(prefix, &uri) {
                return Err(self.coded(XQST0070, "reserved namespace binding"));
            }
            context.namespace(prefix, &uri);
        }
        if !self.take(";") {
            return Err(self.coded(XPST0003, "expected semicolon after namespace declaration"));
        }
        Ok(true)
    }

    fn declares_collation(&self) -> bool {
        self.peek() == "declare"
            && self.next_is("default")
            && self
                .tokens
                .get(self.pos + 2)
                .is_some_and(|t| t.text == "collation")
    }
    fn validate_function(
        &mut self,
        name: &QName,
        arity: usize,
        start: usize,
        direct: bool,
    ) -> Result<(), Error> {
        let put = name.uri == FN && name.local == "put";
        if put && (self.language != Language::XQuery || !matches!(arity, 2 | 3)) {
            return Err(Error::new(
                self.source,
                start,
                XPST0017,
                "unknown function or arity",
            ));
        }
        if arity == 1 && self.context.schemas.constructor(name) {
            return Ok(());
        }
        if self.language == Language::XQuery && (user_namespace(name) || put && direct) {
            self.pending.push(PendingFunction {
                key: (name.clone(), arity),
                offset: start,
                direct,
            });
            return Ok(());
        }
        match functions::signatures::available(name, arity) {
            Some(true) => Ok(()),
            Some(false) | None => Err(Error::new(
                self.source,
                start,
                XPST0017,
                "unknown function or arity",
            )),
        }
    }

    fn arguments(&mut self) -> Result<Vec<Option<Expr>>, Error> {
        self.require("(")?;
        let mut args = vec![];
        if !self.take(")") {
            loop {
                args.push(
                    if self.peek() == "?" && (self.next_is(",") || self.next_is(")")) {
                        self.pos += 1;
                        None
                    } else {
                        Some(self.single()?)
                    },
                );
                if !self.take(",") {
                    break;
                }
            }
            self.require(")")?;
        }
        Ok(args)
    }

    fn annotation(&mut self) -> Result<Option<types::SequenceType>, Error> {
        if self.take("as") {
            Ok(Some(self.sequence_type()?))
        } else {
            Ok(None)
        }
    }

    fn annotations(
        &mut self,
        site: AnnotationSite,
    ) -> Result<(Option<bool>, Option<types::Category>), Error> {
        use types::Category::{Allowed, Required, Simple};
        const XQ: &str = "http://www.w3.org/2012/xquery";
        let mut visibility = None;
        let mut category = None;
        let mut duplicate = false;
        // XQUF compatibility syntax allows bare "updating" anywhere in
        // a declaration's annotation list. Inline functions and tests need %.
        while self.take("%") || (site == AnnotationSite::Declaration && self.peek() == "updating") {
            let name = self.name(XQ)?;
            if name.uri == XQ && matches!(name.local.as_str(), "private" | "public") {
                duplicate |= visibility.replace(name.local == "private").is_some();
            } else if name.uri == XQ && matches!(name.local.as_str(), "updating" | "simple") {
                if category.is_some() {
                    return Err(self.coded(
                        if site == AnnotationSite::Test {
                            XUST0034
                        } else {
                            XUST0033
                        },
                        "duplicate function category annotation",
                    ));
                }
                let assertion = if name.local == "simple" {
                    Simple
                } else if site != AnnotationSite::Test {
                    Required
                } else if self.take("(") {
                    let literal = self.peek();
                    if !literal.starts_with(['\'', '"']) {
                        return Err(self.coded(XPST0003, "expected update assertion string"));
                    }
                    let value = self.string_literal(literal)?;
                    self.require(")")?;
                    match value.as_str() {
                        "required" => Required,
                        "allowed" => Allowed,
                        "prohibited" => Simple,
                        _ => return Err(self.coded(XPST0003, "invalid update assertion")),
                    }
                } else {
                    Allowed
                };
                category = Some(assertion);
                if self.peek() == "(" {
                    return Err(self.coded(XPST0003, "unexpected annotation arguments"));
                }
            } else if !user_namespace(&name) || name.uri == XQ {
                return Err(self.coded(XQST0045, "reserved annotation namespace"));
            }
            // Unknown extension annotations have no implementation-defined behavior.
            if self.take("(") {
                loop {
                    let literal = self.peek();
                    if literal.starts_with(['\'', '"']) {
                        self.string_literal(literal)?;
                    } else if literal.starts_with(|c: char| c.is_ascii_digit())
                        || literal
                            .strip_prefix('.')
                            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
                    {
                        self.pos += 1;
                    } else {
                        return Err(self.coded(XPST0003, "expected an annotation literal"));
                    }
                    if !self.take(",") {
                        break;
                    }
                }
                if !self.take(")") {
                    return Err(self.coded(XPST0003, "expected literal annotation arguments"));
                }
            }
        }
        if duplicate && site == AnnotationSite::Declaration {
            return Err(self.coded(
                if self.peek() == "variable" {
                    XQST0116
                } else {
                    XQST0106
                },
                "duplicate visibility annotation",
            ));
        }
        if category.is_some() && self.peek() == "variable" {
            return Err(self.coded(XUST0032, "function category annotation on a variable"));
        }
        Ok((visibility, category))
    }

    fn inline(&mut self, category: Option<types::Category>) -> Result<Kind, Error> {
        self.pos += 2;
        let f = self.function_body(category.map(|c| c == types::Category::Required))?;
        if self.language == Language::XQuery {
            self.inlines.push(f.clone());
        }
        Ok(Kind::Inline(f))
    }

    fn function_body(&mut self, updating: Option<bool>) -> Result<Arc<Inline>, Error> {
        let mut params = Vec::new();
        let mut names = std::collections::HashSet::new();
        if !self.take(")") {
            loop {
                if !self.take("$") {
                    return Err(self.coded(XPST0003, "expected function parameter"));
                }
                let offset = self.tokens[self.pos].start;
                let name = self.name("")?;
                if !names.insert(name.clone()) {
                    return Err(Error::new(
                        self.source,
                        offset,
                        XQST0039,
                        "duplicate function parameter",
                    ));
                }
                params.push((name, self.annotation()?));
                if !self.take(",") {
                    break;
                }
            }
            if !self.take(")") {
                return Err(self.coded(
                    XPST0003,
                    "expected comma or closing parenthesis after parameter",
                ));
            }
        }
        if updating == Some(true) && self.peek() == "as" {
            return Err(self.coded(
                XUST0028,
                "updating functions cannot declare a return type in strict mode",
            ));
        }
        let result = self.annotation()?;
        if !self.take("{") {
            return Err(self.coded(XPST0003, "expected function body"));
        }
        let outer = self.scope.len();
        self.scope
            .extend(params.iter().map(|(name, _)| name.clone()));
        let body = if self.peek() == "}" {
            Expr {
                offset: self.tokens[self.pos].start,
                kind: Kind::Sequence(vec![]),
            }
        } else {
            self.sequence()?
        };
        self.require("}")?;
        self.scope.truncate(outer);
        Ok(Arc::new(Inline {
            updating: updating.map(OnceLock::from).unwrap_or_default(),
            params,
            result,
            body,
        }))
    }
    fn lookup(&mut self, input: Expr) -> Result<Kind, Error> {
        if self.take("*") {
            return Ok(Kind::Lookup(Box::new(input), None));
        }
        let offset = self.tokens[self.pos].start;
        let token = self.peek();
        let kind = if token == "(" {
            self.primary(token)?
        } else if ncname(token) {
            self.pos += 1;
            Kind::Literal(Atomic::String(token.into()))
        } else if !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()) {
            let n = Atomic::parse_integer(token).ok_or_else(|| self.error("invalid integer"))?;
            self.pos += 1;
            Kind::Literal(n)
        } else {
            return Err(self.coded(
                XPST0003,
                "expected a lookup name, integer, wildcard or parenthesized expression",
            ));
        };
        Ok(Kind::Lookup(
            Box::new(input),
            Some(Box::new(Expr { offset, kind })),
        ))
    }

    fn enclosed(&mut self) -> Result<Expr, Error> {
        let offset = self.tokens[self.pos].start;
        self.require("{")?;
        if self.take("}") {
            return Ok(Expr {
                offset,
                kind: Kind::Sequence(vec![]),
            });
        }
        let expr = self.sequence()?;
        self.require("}")?;
        Ok(expr)
    }

    fn named_constructor(keyword: &str) -> bool {
        matches!(
            keyword,
            "element" | "attribute" | "processing-instruction" | "namespace"
        )
    }

    fn starts_computed_constructor(&self, keyword: &str) -> bool {
        let named = Self::named_constructor(keyword);
        (named || matches!(keyword, "text" | "comment" | "document"))
            && (self.next_is("{")
                || named
                    && self.tokens.get(self.pos + 2).is_some_and(|t| t.text == "{")
                    && !self.next_is("("))
    }

    fn computed_constructor(&mut self, keyword: &str) -> Result<Option<Kind>, Error> {
        if !self.starts_computed_constructor(keyword) {
            return Ok(None);
        }
        self.pos += 1;
        let constructor = if Self::named_constructor(keyword) {
            let name = if self.peek() == "{" {
                self.enclosed()?
            } else {
                let offset = self.tokens[self.pos].start;
                let lexical = self.peek();
                let atom = if matches!(keyword, "processing-instruction" | "namespace") {
                    if !ncname(lexical) {
                        return Err(self.coded(XPST0003, "expected NCName"));
                    }
                    self.pos += 1;
                    Atomic::String(lexical.into())
                } else {
                    let default = if keyword == "element" {
                        self.context.namespaces.get("").map_or("", String::as_str)
                    } else {
                        ""
                    };
                    let q = self.name(default)?;
                    if !ncname(&q.local) {
                        return Err(Error::new(
                            self.source,
                            offset,
                            XPST0003,
                            "invalid constructor name",
                        ));
                    }
                    if lexical.starts_with("Q{") {
                        Atomic::QName(q)
                    } else {
                        schema::derived("QName", lexical.into(), Some(Atomic::QName(q)))
                    }
                };
                Expr {
                    offset,
                    kind: Kind::Literal(atom),
                }
            };
            let body = self.enclosed()?;
            match keyword {
                "element" => Computed::Element(
                    name,
                    body,
                    self.context
                        .constructor_prefixes
                        .iter()
                        .map(|p| (p.clone(), self.context.namespaces[p].clone()))
                        .collect(),
                ),
                "attribute" => Computed::Attribute(name, body),
                "namespace" => Computed::Namespace(name, body),
                _ => Computed::Pi(name, body),
            }
        } else {
            let body = self.enclosed()?;
            match keyword {
                "text" => Computed::Text(body),
                "comment" => Computed::Comment(body),
                _ => Computed::Document(body),
            }
        };
        Ok(Some(Kind::Computed(Arc::new(constructor))))
    }

    fn empty_order(&mut self) -> Result<bool, Error> {
        if self.take("greatest") {
            Ok(true)
        } else if self.take("least") {
            Ok(false)
        } else {
            Err(self.coded(XPST0003, "expected least or greatest"))
        }
    }

    fn key_collation(&mut self) -> Result<Collation, Error> {
        Ok(if self.take("collation") {
            let literal = self.peek();
            if !literal.starts_with(['\'', '"']) {
                return Err(self.coded(XPST0003, "expected collation URI"));
            }
            let offset = self.tokens[self.pos].start;
            let uri = self.string_literal(literal)?;
            Collation::resolve_at(&uri, self.context.base_uri.as_deref())
                .map_err(|_| Error::new(self.source, offset, XQST0076, "unknown FLWOR collation"))?
        } else {
            self.context.collation.clone()
        })
    }

    fn group_by(
        &mut self,
        outer: usize,
        bindings: &mut Vec<Binding>,
        depth: &mut usize,
    ) -> Result<TupleOperation, Error> {
        self.require("group")?;
        if !self.take("by") {
            return Err(self.coded(XPST0003, "expected group by"));
        }
        let mut keys = Vec::new();
        loop {
            if !self.take("$") {
                return Err(self.coded(XPST0003, "expected grouping variable"));
            }
            let offset = self.tokens[self.pos].start;
            let name = self.name("")?;
            let required = if self.take("as") {
                Some(self.sequence_type()?)
            } else {
                None
            };
            if self.take(":=") {
                if *depth >= MAX_PARSE_DEPTH {
                    return Err(self.error("expression nesting limit exceeded"));
                }
                *depth += 1;
                // A computed grouping specification introduces a binding before
                // grouping, visible to later specifications in the same clause.
                let value = self.single()?;
                bindings.push(Binding::Let(name.clone(), value));
                self.scope.push(name.clone());
            } else if required.is_some() {
                return Err(self.coded(XPST0003, "typed grouping variable requires an initializer"));
            } else if !self.scope[outer..].contains(&name) {
                return Err(Error::new(
                    self.source,
                    offset,
                    XQST0094,
                    "grouping variable must be bound by this FLWOR",
                ));
            }
            let collation = self.key_collation()?;
            keys.retain(|k: &GroupKey| k.name != name);
            keys.push(GroupKey {
                name,
                offset,
                required,
                collation,
            });
            if !self.take(",") {
                break;
            }
        }
        let mut members = Vec::new();
        for name in &self.scope[outer..] {
            if !keys.iter().any(|key| key.name == *name) && !members.contains(name) {
                members.push(name.clone());
            }
        }
        Ok(TupleOperation::Group { keys, members })
    }

    fn order_keys(&mut self) -> Result<Vec<OrderKey>, Error> {
        // Both forms use a stable sort, which is also valid for plain order by.
        self.take("stable");
        if !self.take("order") || !self.take("by") {
            return Err(self.coded(XPST0003, "expected order by"));
        }
        let mut keys = Vec::new();
        loop {
            let expr = self.single()?;
            let descending = self.take("descending");
            if !descending {
                self.take("ascending");
            }
            let empty_greatest = if self.take("empty") {
                self.empty_order()?
            } else {
                self.context.empty_greatest
            };
            let collation = self.key_collation()?;
            if matches!(
                self.peek(),
                "ascending" | "descending" | "empty" | "collation"
            ) {
                return Err(self.coded(XPST0003, "unexpected order modifier"));
            }
            keys.push(OrderKey {
                expr,
                descending,
                empty_greatest,
                collation,
            });
            if !self.take(",") {
                break;
            }
        }
        Ok(keys)
    }

    fn window_boundary(
        &mut self,
        names: &mut std::collections::HashSet<QName>,
    ) -> Result<WindowBoundary, Error> {
        let mut variables = [None, None, None, None];
        for (slot, keyword) in variables.iter_mut().zip(["", "at", "previous", "next"]) {
            if keyword.is_empty() {
                if self.peek() != "$" {
                    continue;
                }
            } else if !self.take(keyword) {
                continue;
            }
            if !self.take("$") {
                return Err(self.coded(XPST0003, "expected window variable"));
            }
            let offset = self.tokens[self.pos].start;
            let name = self.name("")?;
            if !names.insert(name.clone()) {
                return Err(Error::new(
                    self.source,
                    offset,
                    XQST0103,
                    "duplicate window variable",
                ));
            }
            self.scope.push(name.clone());
            *slot = Some(name);
        }
        if !self.take("when") {
            return Err(self.coded(XPST0003, "expected when in window condition"));
        }
        Ok(WindowBoundary {
            variables,
            condition: self.single()?,
        })
    }

    fn window_clause(&mut self) -> Result<Binding, Error> {
        let sliding = self.take("sliding");
        if !sliding {
            self.require("tumbling")?;
        }
        if !self.take("window") || !self.take("$") {
            return Err(self.coded(XPST0003, "expected window variable"));
        }
        let name = self.name("")?;
        let required = self.annotation()?;
        if !self.take("in") {
            return Err(self.coded(XPST0003, "expected window input"));
        }
        let input = self.single()?;
        if !self.take("start") {
            return Err(self.coded(XPST0003, "expected window start"));
        }
        let mut names = std::collections::HashSet::from([name.clone()]);
        let start = self.window_boundary(&mut names)?;
        let only = self.take("only");
        let end = if self.take("end") {
            Some(self.window_boundary(&mut names)?)
        } else if only || sliding {
            return Err(self.coded(XPST0003, "expected window end"));
        } else {
            None
        };
        self.scope.push(name.clone());
        Ok(Binding::Window(Arc::new(Window {
            name,
            required,
            input,
            sliding,
            start,
            end,
            only,
        })))
    }

    fn binding_expression(&mut self, first: &str) -> Result<Kind, Error> {
        let quantified = matches!(first, "every" | "some");
        let chain = self.language == Language::XQuery && !quantified;
        let outer = self.scope.len();
        let mut bindings = Vec::new();
        let mut stages = Vec::new();
        let mut clause = first;
        let mut flat_lets = 0;
        let mut depth = self.depth;
        self.pos += 1;
        loop {
            if chain && clause == "let" {
                flat_lets += 1;
                if flat_lets > MAX_FLAT_LETS {
                    return Err(self.error("too many let bindings"));
                }
            } else {
                if depth >= MAX_PARSE_DEPTH {
                    return Err(self.error("expression nesting limit exceeded"));
                }
                depth += 1;
            }
            if chain && clause == "for" && matches!(self.peek(), "sliding" | "tumbling") {
                bindings.push(self.window_clause()?);
            } else {
                self.require("$")?;
                let name = self.name("")?;
                let required = if self.language == Language::XQuery && self.take("as") {
                    if self.peek() == "in" {
                        return Err(self.coded(XPST0003, "expected binding type"));
                    }
                    Some(self.sequence_type()?)
                } else {
                    None
                };
                let xquery_for = chain && clause == "for";
                let allowing_empty = xquery_for && self.take("allowing");
                if allowing_empty && !self.take("empty") {
                    return Err(self.coded(XPST0003, "expected empty after allowing"));
                }
                let position = if xquery_for && self.take("at") {
                    if !self.take("$") {
                        return Err(self.coded(XPST0003, "expected positional variable"));
                    }
                    let offset = self.tokens[self.pos].start;
                    let pos = self.name("")?;
                    if pos == name {
                        return Err(Error::new(
                            self.source,
                            offset,
                            XQST0089,
                            "positional and item variables must differ",
                        ));
                    }
                    Some(pos)
                } else {
                    None
                };
                if (xquery_for || quantified) && matches!(self.peek(), "as" | "at" | "allowing") {
                    return Err(self.coded(XPST0003, "misplaced for binding modifier"));
                }
                self.require(if clause == "let" { ":=" } else { "in" })?;
                // Initializers can see earlier bindings of the same name.
                let mut value = self.single()?;
                if (xquery_for || quantified) && matches!(self.peek(), "as" | "at" | "allowing") {
                    return Err(self.coded(XPST0003, "for modifiers must precede in"));
                }
                self.scope.push(name.clone());
                bindings.push(if clause == "let" {
                    if let Some(target) = required {
                        value = Expr {
                            offset: value.offset,
                            kind: Kind::Type(types::Operator::Declared(target), Box::new(value)),
                        };
                    }
                    Binding::Let(name, value)
                } else {
                    self.scope.extend(position.iter().cloned());
                    Binding::For(
                        Arc::new(ForBinding {
                            name,
                            position,
                            allowing_empty,
                            required,
                        }),
                        value,
                    )
                });
                if self.take(",") {
                    if self.peek() != "$" {
                        return Err(self.coded(XPST0003, "expected another variable binding"));
                    }
                    continue;
                }
            }
            while chain
                && matches!(
                    self.peek(),
                    "where" | "stable" | "order" | "group" | "count"
                )
            {
                if self.take("count") {
                    if depth >= MAX_PARSE_DEPTH {
                        return Err(self.error("expression nesting limit exceeded"));
                    }
                    depth += 1;
                    if !self.take("$") {
                        return Err(self.coded(XPST0003, "expected count variable"));
                    }
                    let name = self.name("")?;
                    if self.peek() == "," {
                        return Err(self.coded(XPST0003, "expected one count variable"));
                    }
                    self.scope.push(name.clone());
                    bindings.push(Binding::Count(name));
                } else if self.take("where") {
                    if depth >= MAX_PARSE_DEPTH {
                        return Err(self.error("expression nesting limit exceeded"));
                    }
                    depth += 1;
                    bindings.push(Binding::Where(self.single()?));
                } else {
                    let operation = if self.peek() == "group" {
                        self.group_by(outer, &mut bindings, &mut depth)?
                    } else {
                        TupleOperation::Order(self.order_keys()?)
                    };
                    stages.push(FlworStage {
                        bindings: std::mem::take(&mut bindings),
                        operation,
                    });
                }
            }
            if chain
                && (matches!(self.peek(), "let" | "for") && self.next_is("$")
                    || self.peek() == "for"
                        && (self.next_is("tumbling") || self.next_is("sliding")))
            {
                clause = self.peek();
                self.pos += 1;
                continue;
            }
            break;
        }
        if chain && !self.take("return") {
            return Err(self.coded(XPST0003, "expected FLWOR clause or return"));
        } else if !chain {
            self.require(if quantified { "satisfies" } else { "return" })?;
        }
        let mut body = self.single()?;
        self.scope.truncate(outer);
        if bindings
            .iter()
            .any(|b| matches!(b, Binding::Window(_) | Binding::Count(_)))
        {
            stages.push(FlworStage {
                bindings: std::mem::take(&mut bindings),
                operation: TupleOperation::Emit,
            });
        }
        // Keep clauses after the final grouping or sort (or the entire unsorted query) lazy.
        for binding in bindings.into_iter().rev() {
            let tail = Box::new(body);
            body = match binding {
                Binding::Window(_) | Binding::Count(_) => unreachable!("handled by tuple stream"),
                Binding::Let(name, source) => Expr {
                    offset: source.offset,
                    kind: Kind::Let(name, Box::new(source), tail),
                },
                Binding::For(binding, source) => Expr {
                    offset: source.offset,
                    kind: if quantified {
                        Kind::Quantified(first == "every", binding, Box::new(source), tail)
                    } else {
                        Kind::For(binding, Box::new(source), tail)
                    },
                },
                Binding::Where(condition) => {
                    let offset = condition.offset;
                    Expr {
                        offset,
                        kind: Kind::If {
                            condition: Box::new(condition),
                            then_branch: tail,
                            else_branch: Box::new(Expr {
                                offset,
                                kind: Kind::Sequence(vec![]),
                            }),
                        },
                    }
                }
            };
        }
        if stages.is_empty() {
            Ok(body.kind)
        } else {
            Ok(Kind::Flwor(stages.into(), Arc::new(body)))
        }
    }

    fn string_constructor(&mut self) -> Result<Kind, Error> {
        let mut parts = vec![];
        let mut start = self.tokens[self.pos].start + STRING_CONSTRUCTOR_DELIM_LEN;
        self.pos += 1;
        loop {
            let end = self.tokens[self.pos].start;
            if start < end {
                let text = self.source[start..end]
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                parts.push(Expr {
                    offset: start,
                    kind: Kind::Literal(Atomic::String(text)),
                });
            }
            if self.take("]``") {
                break;
            }
            self.require("`{")?;
            if self.peek() != "}`" {
                parts.push(self.sequence()?);
            }
            start = self.tokens[self.pos].start + 2;
            self.require("}`")?;
        }
        Ok(Kind::StringConstructor(parts))
    }
    fn extension(&mut self) -> Result<Kind, Error> {
        while let Some(raw) = self.peek().strip_prefix("(#") {
            let body = raw[..raw.len() - 2].trim_start();
            let from = if body.starts_with("Q{") {
                body.find('}')
                    .ok_or_else(|| self.coded(XPST0003, "invalid pragma EQName"))?
                    + 1
            } else {
                0
            };
            let end = body[from..]
                .find(char::is_whitespace)
                .map_or(body.len(), |i| i + from);
            let name = &body[..end];
            resolve_eqname(name, &self.context.namespaces)
                .map_err(|code| self.coded(code, "invalid pragma name"))?;
            self.pos += 1;
        }
        if self.peek() != "{" {
            return Err(self.coded(XPST0003, "expected extension body"));
        }
        if self.next_is("}") {
            return Err(self.coded(XQST0079, "unknown pragma requires a fallback expression"));
        }
        Ok(Kind::Sequence(vec![self.enclosed()?]))
    }
    fn primary(&mut self, s: &str) -> Result<Kind, Error> {
        if self.language == Language::XQuery {
            if s == "validate"
                && ["{", "strict", "lax", "type"]
                    .iter()
                    .any(|t| self.next_is(t))
            {
                self.pos += 1;
                let mut mode = validation::Mode::Strict;
                if self.take("type") {
                    let default = self.context.namespaces.get("").map_or("", String::as_str);
                    let q = self.name(default)?;
                    mode = if q.uri == XS && q.local == "untyped" {
                        validation::Mode::Untyped
                    } else {
                        validation::Mode::Type(
                            self.context
                                .schemas
                                .type_id(&q.uri, &q.local)
                                .ok_or_else(|| self.coded(XQST0104, "unknown validation type"))?,
                        )
                    };
                } else if self.take("lax") {
                    mode = validation::Mode::Lax;
                } else {
                    self.take("strict");
                }
                self.require("{")?;
                if self.peek() == "}" {
                    return Err(self.coded(XPST0003, "expected validation expression"));
                }
                let arg = self.sequence()?;
                self.require("}")?;
                if matches!(self.peek(), "/" | "//" | "[" | "?" | "(" | "!") {
                    return Err(self.coded(
                        XPST0003,
                        "parenthesize validate before a path or postfix expression",
                    ));
                }
                return Ok(Kind::Validate(mode, Box::new(arg)));
            }
            if s == "``[" {
                return self.string_constructor();
            }
            if s.starts_with("(#") {
                return self.extension();
            }
            if matches!(s, "ordered" | "unordered") && self.next_is("{") {
                self.pos += 1;
                return Ok(Kind::Sequence(vec![self.enclosed()?]));
            }
            if s == "%" {
                let (visibility, category) = self.annotations(AnnotationSite::Inline)?;
                if visibility.is_some() {
                    return Err(self.coded(XQST0125, "inline functions cannot declare visibility"));
                }
                if self.peek() != "function" || !self.next_is("(") {
                    return Err(self.coded(XPST0003, "expected inline function"));
                }
                return self.inline(category);
            }
        }
        if self.language == Language::XQuery
            && let Some(kind) = self.computed_constructor(s)?
        {
            return Ok(kind);
        }
        if self.language == Language::XQuery
            && s.starts_with('<')
            && let Some(raw) = self.constructors.remove(&self.tokens[self.pos].start)
        {
            self.pos += 1;
            return Ok(Kind::Direct(Arc::new(self.compile_xml(raw, self.context)?)));
        }
        if self.take("?") {
            return self.lookup(Expr {
                offset: self.tokens[self.pos - 1].start,
                kind: Kind::Context,
            });
        }
        if s == "map" && self.next_is("{") {
            self.pos += 2;
            let mut pairs = vec![];
            if !self.take("}") {
                loop {
                    if self.peek() == "}" {
                        return Err(self.coded(XPST0003, "expected a map entry after comma"));
                    }
                    let k = self.single()?;
                    if !self.take(":") {
                        return Err(self.coded(XPST0003, "expected : after map key"));
                    }
                    pairs.push((k, self.single()?));
                    if !self.take(",") {
                        break;
                    }
                }
                self.require("}")?
            }
            return Ok(Kind::Map(pairs));
        }
        let curly = s == "array" && self.next_is("{");
        if curly || s == "[" {
            self.pos += if curly { 2 } else { 1 };
            let end = if curly { "}" } else { "]" };
            let mut v = vec![];
            if !self.take(end) {
                loop {
                    v.push(self.single()?);
                    if !self.take(",") {
                        break;
                    }
                }
                self.require(end)?
            }
            return Ok(Kind::Array(v, curly));
        }
        if s == "function" && self.next_is("(") {
            return self.inline(None);
        }
        if s == "!" {
            return Err(self.coded(XPST0003, "simple map requires a left operand"));
        }
        if s == "if" && self.next_is("(") {
            return Err(self.coded(XPST0003, "parenthesize a conditional used as an operand"));
        }
        if self.take("(") {
            if self.take(")") {
                return Ok(Kind::Sequence(vec![]));
            }
            let expr = self.sequence()?;
            self.require(")")?;
            return Ok(Kind::Sequence(vec![expr]));
        }
        if self.take(".") {
            return Ok(Kind::Context);
        }
        if self.take("$") {
            let offset = self.tokens[self.pos - 1].start;
            let name = self.name("")?;
            if !self.scope.contains(&name) {
                self.externals.push((name.clone(), offset));
            }
            return Ok(Kind::Variable(name));
        }
        if s == "for" && self.language == Language::XQuery {
            if self.next_is("window")
                && self.tokens.get(self.pos + 2).is_some_and(|t| t.text == "$")
            {
                return Err(self.coded(XPST0003, "expected sliding or tumbling before window"));
            }
            if self.next_is("tumbling") || self.next_is("sliding") {
                return self.binding_expression(s);
            }
        }
        if matches!(s, "for" | "let" | "every" | "some") && self.next_is("$") {
            return self.binding_expression(s);
        }
        if s.starts_with(['\'', '"']) {
            return Ok(Kind::Literal(Atomic::String(self.string_literal(s)?)));
        }
        if s != ".." && s.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            let n = s;
            let bad = || self.error("invalid or out-of-range number");
            let atomic = if n.contains(['e', 'E']) {
                Atomic::Double(n.parse().map_err(|_| bad())?)
            } else if n.contains('.') {
                Atomic::Decimal(Decimal::from_str_exact(n).map_err(|_| bad())?)
            } else {
                Atomic::parse_integer(n).ok_or_else(bad)?
            };
            self.pos += 1;
            return Ok(Kind::Literal(atomic));
        }
        if self.next_is("#") {
            if reserved_function_name(s) {
                return Err(self.coded(XPST0003, "reserved function name"));
            }
            let start = self.tokens[self.pos].start;
            let name = self.name(&self.context.function_namespace)?;
            self.require("#")?;
            let digits = self.peek();
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(self.coded(XPST0003, "expected integer function arity"));
            }
            let arity = digits
                .parse::<usize>()
                .map_err(|_| self.coded(FOAR0002, "function arity out of range"))?;
            self.pos += 1;
            self.validate_function(&name, arity, start, false)?;
            return Ok(Kind::Reference(name, arity));
        }
        if self.function_call() {
            if reserved_function_name(s) {
                return Err(self.coded(XPST0003, "reserved function name"));
            }
            let start = self.tokens[self.pos].start;
            let name = self.name(&self.context.function_namespace)?;
            let args = self.arguments()?;
            self.validate_function(&name, args.len(), start, args.iter().all(Option::is_some))?;
            if user_namespace(&name)
                || (name.uri == FN && name.local == "put")
                || args.iter().any(Option::is_none)
            {
                let target = Expr {
                    offset: start,
                    kind: Kind::Reference(name, args.len()),
                };
                return Ok(Kind::Invoke(Box::new(target), args));
            }
            let mut args: Vec<_> = args.into_iter().flatten().collect();
            if name.uri == XS {
                return Ok(Kind::Constructor(name.local, Box::new(args.remove(0))));
            }
            return Ok(Kind::Call(
                functions::signatures::key(&name).into_owned(),
                args,
            ));
        }
        self.path(if matches!(s, "/" | "//") {
            Start::Root
        } else {
            Start::Focus
        })
    }
    fn function_call(&self) -> bool {
        self.next_is("(")
            && !matches!(
                self.peek(),
                "/" | "//"
                    | "node"
                    | "text"
                    | "comment"
                    | "processing-instruction"
                    | "element"
                    | "attribute"
                    | "document-node"
                    | "schema-element"
                    | "schema-attribute"
                    | "namespace-node"
            )
    }
    fn path(&mut self, start: Start) -> Result<Kind, Error> {
        use Axis::{
            Ancestor, AncestorOrSelf, Attribute, Child, Descendant, DescendantOrSelf, Following,
            FollowingSibling, Parent, Preceding, PrecedingSibling, SelfNode,
        };
        let mut steps = vec![];
        loop {
            let deep = self.take("//");
            if !deep
                && self.take("/")
                && steps.is_empty()
                && matches!(start, Start::Root)
                && (matches!(self.peek(), "" | ")" | "," | "]" | "}" | "}`" | ";")
                    || precedence(self.peek()) > 0
                        && self.peek() != "*"
                        // Only XQuery can start a constructor step with '<'.
                        && !(self.language == Language::XQuery && self.peek() == "<")
                        && !ncname(self.peek()))
            {
                break;
            }
            if self.peek() == "<" && !self.constructors.contains_key(&self.tokens[self.pos].start) {
                return Err(self.coded(XPST0003, "expected path step"));
            }
            if matches!(self.peek(), "$" | "?" | "(" | "[")
                || self.next_is("#")
                || matches!(self.peek(), "map" | "array") && self.next_is("{")
                || self.language == Language::XQuery
                    && (matches!(self.peek(), "``[" | "%")
                        || matches!(self.peek(), "ordered" | "unordered") && self.next_is("{")
                        || self.constructors.contains_key(&self.tokens[self.pos].start)
                        || self.starts_computed_constructor(self.peek()))
                || self
                    .peek()
                    .starts_with(|c: char| c.is_ascii_digit() || matches!(c, '\'' | '"'))
                || self.function_call()
                    && self
                        .peek()
                        .starts_with(|c: char| c.is_alphabetic() || c == '_')
            {
                if deep {
                    steps.push(Step {
                        deep: false,
                        axis: DescendantOrSelf,
                        test: Test::Any,
                        predicates: vec![],
                    })
                }
                let offset = self.tokens[self.pos].start;
                let left = Expr {
                    kind: Kind::Path(start, steps),
                    offset,
                };
                let right = self.postfix()?;
                return Ok(Kind::ComputedStep {
                    input: Box::new(left),
                    step: Box::new(right),
                    intermediate: matches!(self.peek(), "/" | "//"),
                });
            }
            let (axis, test) = if self.take("..") {
                (Parent, Test::Any)
            } else if self.take(".") {
                (SelfNode, Test::Any)
            } else {
                let axis = if self.take("@") {
                    Attribute
                } else if self.next_is("::") {
                    let axis = match self.peek() {
                        "child" => Child,
                        "attribute" => Attribute,
                        "parent" => Parent,
                        "self" => SelfNode,
                        "ancestor" => Ancestor,
                        "ancestor-or-self" => AncestorOrSelf,
                        "descendant" => Descendant,
                        "descendant-or-self" => DescendantOrSelf,
                        "preceding" => Preceding,
                        "following" => Following,
                        "preceding-sibling" => PrecedingSibling,
                        "following-sibling" => FollowingSibling,
                        "namespace" if self.language == Language::XPath => {
                            return Err(self.error("unsupported namespace axis"));
                        }
                        _ => return Err(self.coded(XPST0003, "unknown axis")),
                    };
                    self.pos += 2;
                    axis
                } else if matches!(self.peek(), "attribute" | "schema-attribute")
                    && self.next_is("(")
                {
                    Attribute
                } else if self.language == Language::XQuery
                    && self.peek() == "namespace-node"
                    && self.next_is("(")
                {
                    return Err(self.coded(
                        XQST0134,
                        "namespace-node() requires an explicit axis in XQuery",
                    ));
                } else {
                    Child
                };
                (axis, self.test(axis == Attribute)?)
            };
            steps.push(Step {
                deep,
                axis,
                test,
                predicates: self.predicates()?,
            });
            if !matches!(self.peek(), "/" | "//") {
                break;
            }
        }
        Ok(Kind::Path(start, steps))
    }
    fn schema_name(&mut self, usage: TypeUse) -> Result<String, Error> {
        let offset = self.tokens[self.pos].start;
        let default = self.context.namespaces.get("").map_or("", String::as_str);
        let name = self.name(default)?;
        let local = name.local.as_str();
        if usage == TypeUse::Cast
            && name.uri == XS
            && matches!(local, "anyAtomicType" | "anySimpleType" | "NOTATION")
        {
            return Err(Error::new(
                self.source,
                offset,
                XPST0080,
                "abstract cast target",
            ));
        }
        let known = if usage == TypeUse::Annotation {
            schema::known(local)
                || matches!(
                    local,
                    "anyAtomicType" | "anySimpleType" | "anyType" | "untyped" | "NOTATION"
                )
        } else if usage == TypeUse::Cast {
            schema::known(local)
        } else {
            matches!(local, "anyAtomicType" | "NOTATION")
                || schema::known(local) && !matches!(local, "NMTOKENS" | "IDREFS" | "ENTITIES")
        };
        if name.uri != XS
            && let Some(id) = self.context.schemas.type_id(&name.uri, local)
            && (usage == TypeUse::Annotation
                || self.context.schemas.definition(id).is_some_and(|d| !d.complex))
        {
            return Ok(crate::schema::type_key(&name));
        }
        if name.uri != XS || !known {
            let code = if usage == TypeUse::Annotation {
                XPST0008
            } else if usage == TypeUse::Cast && self.language == Language::XQuery {
                XQST0052
            } else {
                XPST0051
            };
            return Err(Error::new(
                self.source,
                offset,
                code,
                "unknown or invalid type name",
            ));
        }
        Ok(name.local)
    }

    fn type_operator(&mut self, op: &str) -> Result<types::Operator, Error> {
        use types::Operator;
        let keyword = if op == "instance" { "of" } else { "as" };
        if !self.take(keyword) {
            return Err(self.coded(XPST0003, "expected type operator keyword"));
        }
        if matches!(op, "cast" | "castable") {
            if self.next_is("(") || self.peek() == "(" {
                return Err(self.coded(XPST0003, "expected a single type name"));
            }
            let target = self.schema_name(TypeUse::Cast)?;
            return Ok(Operator::Cast {
                target,
                optional: self.take("?"),
                test: op == "castable",
            });
        }
        let target = self.sequence_type()?;
        Ok(if op == "instance" {
            Operator::Instance(target)
        } else {
            Operator::Treat(target)
        })
    }

    fn atomic_item_type(&mut self) -> Result<types::ItemType, Error> {
        use types::ItemType;
        let key = self.schema_name(TypeUse::Item)?;
        Ok(if let Some(id) = self.context.schemas.by_key(&key) {
            let mut members = vec![];
            if !self.context.schemas.atomic_members(id, &mut members) {
                return Err(self.coded(XPST0051, "expected an atomic or pure union type"));
            }
            ItemType::Schema(key, members, self.context.schemas.clone())
        } else {
            ItemType::Atomic(key)
        })
    }
    fn sequence_type(&mut self) -> Result<types::SequenceType, Error> {
        use types::{Occurrence, SequenceType};
        let target = if self.peek() == "empty-sequence" && self.next_is("(") {
            self.pos += 2;
            self.require(")")?;
            if self.peek() == "?" {
                return Err(self.coded(
                    XPST0003,
                    "empty-sequence cannot have an occurrence indicator",
                ));
            }
            SequenceType::Empty
        } else {
            let item = self.item_type()?;
            let occurrence = if self.take("?") {
                Occurrence::Optional
            } else if self.take("*") {
                Occurrence::Many
            } else if self.take("+") {
                Occurrence::NonEmpty
            } else {
                Occurrence::One
            };
            SequenceType::Items(item, occurrence)
        };
        Ok(target)
    }

    fn function_test(&mut self, category: types::Category) -> Result<types::ItemType, Error> {
        self.pos += 2;
        if self.take("*") {
            if !self.take(")") {
                return Err(self.coded(XPST0003, "expected ) after function wildcard"));
            }
            return Ok(types::ItemType::Function(category));
        }
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("function type nesting limit exceeded"));
        }
        self.depth += 1;
        let mut params = Vec::new();
        if !self.take(")") {
            loop {
                params.push(self.sequence_type()?);
                if !self.take(",") {
                    break;
                }
            }
            if !self.take(")") {
                return Err(self.coded(XPST0003, "expected ) after function parameter types"));
            }
        }
        if !self.take("as") {
            return Err(self.coded(XPST0003, "expected function return type"));
        }
        let result = self.sequence_type()?;
        self.depth -= 1;
        Ok(types::ItemType::Typed(Arc::new(types::Signature {
            category,
            params,
            result,
        })))
    }

    fn item_type(&mut self) -> Result<types::ItemType, Error> {
        use types::ItemType;
        let mut parens = 0;
        while self.take("(") {
            parens += 1;
            if parens + self.depth > MAX_PARSE_DEPTH {
                return Err(self.error("type nesting limit exceeded"));
            }
        }
        let mut category = types::Category::Simple;
        if self.language == Language::XQuery && self.peek() == "%" {
            category = self
                .annotations(AnnotationSite::Test)?
                .1
                .unwrap_or_default();
            if self.peek() != "function" {
                return Err(self.coded(XPST0003, "expected annotated function test"));
            }
        }
        let item = if !self.next_is("(") {
            self.atomic_item_type()?
        } else {
            match self.peek() {
                "item" => {
                    self.pos += 2;
                    self.require(")")?;
                    ItemType::Any
                }
                "function" => self.function_test(category)?,
                kind @ ("map" | "array") => {
                    self.pos += 2;
                    let test = if self.take("*") {
                        if kind == "map" {
                            ItemType::Map
                        } else {
                            ItemType::Array
                        }
                    } else {
                        if self.depth >= MAX_PARSE_DEPTH {
                            return Err(self.error("collection type nesting limit exceeded"));
                        }
                        self.depth += 1;
                        let t = if kind == "map" {
                            let key = self.atomic_item_type()?;
                            if !self.take(",") {
                                return Err(
                                    self.coded(XPST0003, "expected , after atomic map key type")
                                );
                            }
                            ItemType::MapOf(Box::new(key), Box::new(self.sequence_type()?))
                        } else {
                            ItemType::ArrayOf(Box::new(self.sequence_type()?))
                        };
                        self.depth -= 1;
                        t
                    };
                    self.require(")")?;
                    test
                }
                "empty-sequence" => {
                    return Err(self.coded(XPST0003, "empty-sequence is not an item type"));
                }
                "element"
                | "attribute"
                | "document-node"
                | "node"
                | "text"
                | "comment"
                | "namespace-node"
                | "schema-element"
                | "schema-attribute"
                | "processing-instruction" => {
                    ItemType::Node(Box::new(self.test(false)?), self.context.schemas.clone())
                }
                _ => return Err(self.coded(XPST0003, "invalid item type")),
            }
        };
        for _ in 0..parens {
            self.require(")")?
        }
        Ok(item)
    }
    fn test(&mut self, attribute: bool) -> Result<Test, Error> {
        let token = self.peek();
        if self.next_is("(") {
            self.pos += 2;
            let test = match token {
                "node" => Test::Any,
                "namespace-node" => Test::Namespace,
                "text" => Test::Text,
                "comment" => Test::Comment,
                "element" | "attribute" => {
                    let default = if token == "attribute" {
                        ""
                    } else {
                        self.context.namespaces.get("").map_or("", String::as_str)
                    };
                    let name = if self.peek() == ")" || self.take("*") {
                        None
                    } else {
                        Some(self.name(default)?)
                    };
                    let annotation = if self.take(",") {
                        let name = self.schema_name(TypeUse::Annotation)?;
                        Some(name)
                    } else {
                        None
                    };
                    if token == "element" {
                        let nillable = annotation.is_none() || self.take("?");
                        Test::Element(name, annotation, nillable)
                    } else {
                        Test::Attribute(name, annotation)
                    }
                }
                "schema-element" | "schema-attribute" => {
                    if self.peek().starts_with('*') || self.peek().ends_with(":*") {
                        return Err(self.coded(XPST0003, "schema test requires a QName"));
                    }
                    let default = self.context.namespaces.get("").map_or("", String::as_str);
                    let q = self.name(default)?;
                    let attr = token == "schema-attribute";
                    let r = &self.context.schemas;
                    let d = if attr {
                        r.attribute(&q.uri, &q.local)
                    } else {
                        r.element(&q.uri, &q.local)
                    }
                    .ok_or_else(|| self.coded(XPST0008, "unknown schema declaration"))?;
                    let ty = Some(r.annotation_key(d.type_id));
                    if attr {
                        Test::Attribute(Some(q), ty)
                    } else {
                        let mut choices = vec![Test::Element(Some(q.clone()), ty, d.nillable)];
                        for member in r.substitutions.keys().filter(|m| r.substitutes(m, &q)) {
                            let Some(dec) = r.element(&member.uri, &member.local) else {
                                continue;
                            };
                            let mut members = vec![];
                            if r.atomic_members(dec.type_id, &mut members) && members.len() > 1 {
                                choices.extend(members.into_iter().map(|ty| {
                                    Test::Element(Some(member.clone()), Some(ty), dec.nillable)
                                }));
                            }
                            choices.push(Test::Element(
                                Some(member.clone()),
                                Some(r.annotation_key(dec.type_id)),
                                dec.nillable,
                            ));
                        }
                        if choices.len() == 1
                            && let Some(single) = choices.pop()
                        {
                            single
                        } else {
                            Test::Alternatives(choices)
                        }
                    }
                }
                "document-node" => {
                    let child = if matches!(self.peek(), "element" | "schema-element")
                        && self.next_is("(")
                    {
                        Some(Box::new(self.test(false)?))
                    } else {
                        None
                    };
                    Test::Document(child)
                }
                "processing-instruction" => {
                    let target = if self.peek() == ")" {
                        None
                    } else {
                        let token = self.peek();
                        let offset = self.tokens[self.pos].start;
                        let target = if token.starts_with(['\'', '"']) {
                            self.string_literal(token)?
                                .trim_matches([' ', '\t', '\r', '\n'])
                                .to_owned()
                        } else {
                            if !ncname(token) {
                                return Err(
                                    self.coded(XPST0003, "expected processing instruction target")
                                );
                            }
                            self.pos += 1;
                            token.to_owned()
                        };
                        if !ncname(&target) {
                            return Err(Error::new(
                                self.source,
                                offset,
                                XPTY0004,
                                "instruction target must be an NCName",
                            ));
                        }
                        Some(target)
                    };
                    Test::Pi(target)
                }
                _ => return Err(self.coded(XPST0003, "invalid node test")),
            };
            self.require(")")?;
            return Ok(test);
        }
        if self.take("*") {
            return Ok(Test::Wildcard {
                uri: None,
                local: None,
            });
        }
        if let Some(uri) = token.strip_prefix("Q{").and_then(|s| s.strip_suffix("}*")) {
            let uri = self.expanded_uri(uri)?;
            self.pos += 1;
            return Ok(Test::Wildcard {
                uri: Some(uri),
                local: None,
            });
        }
        if let Some(local) = token.strip_prefix("*:") {
            self.pos += 1;
            return Ok(Test::Wildcard {
                uri: None,
                local: Some(local.into()),
            });
        }
        if let Some(prefix) = token.strip_suffix(":*") {
            let uri = self
                .context
                .namespaces
                .get(prefix)
                .ok_or_else(|| self.coded(XPST0081, "unknown namespace prefix"))?;
            self.pos += 1;
            return Ok(Test::Wildcard {
                uri: Some(uri.clone()),
                local: None,
            });
        }
        let default = if attribute {
            ""
        } else {
            self.context.namespaces.get("").map_or("", String::as_str)
        };
        Ok(Test::Name(self.name(default)?))
    }
}
