//! Compile a core XSLT 3.0 stylesheet once and dispatch against borrowed XDM nodes.
mod bindings;
use crate::query::{Atomic, BindingType, Sequence};
use bindings::{Binding, Initializer};
mod compiler;
pub(crate) use compiler::PackageScope;
pub use compiler::PackageSource;
mod execute;
use crate::query::{Collation, Group};
pub(crate) use execute::{Functions, snapshot};
pub use serialization::{ResultDocument, Transformation};

#[derive(Debug)]
struct Sort {
    key: Initializer,
    order: Option<Vec<Segment>>,
    data_type: Option<Vec<Segment>>,
    collation: Option<Vec<Segment>>,
    default: Collation,
    lang: Option<Vec<Segment>>,
    case_order: Option<Vec<Segment>>,
    stable: Option<Vec<Segment>>,
}
#[derive(Debug)]
struct Merge {
    sources: Vec<MergeSource>,
    action: Vec<Instruction>,
}
#[derive(Debug)]
struct MergeSource {
    name: Option<String>,
    anchors: Option<Query>,
    load: Option<Query>,
    accumulators: AccumulatorNames,
    relative_base: String,
    validation: Validation,
    snapshot: bool,
    select: Query,
    sort: bool,
    keys: Vec<Sort>,
}
#[derive(Debug)]
enum Grouping {
    Key {
        query: Query,
        adjacent: bool,
        composite: bool,
        collation: Option<Vec<Segment>>,
        default: Collation,
    },
    Pattern {
        predicates: Vec<Query>,
        patterns: Vec<patterns::Pattern>,
        ending: bool,
    },
}

mod output;
mod patterns;
mod serialization;
mod streamability;
mod templates;
mod whitespace;

use crate::query::{DynamicContext, Item, Language, Node, QName, Query, StaticContext};
use crate::{Document, DocumentBuilder, Name, NodeKind, ValueKind};
use rust_decimal::Decimal;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub(crate) struct Location {
    module: std::sync::Arc<str>,
    line: usize,
    column: usize,
}
#[derive(Debug, Clone, Default)]
pub(crate) struct Failure {
    pub(crate) location: Option<std::sync::Arc<Location>>,
    pub(crate) global: bool,
    pub(crate) payload: Option<std::sync::Arc<()>>,
    diagnostic: Option<usize>,
}
#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Error {
    pub(crate) failure: Failure,
    pub code: String,
    pub message: String,
    /// Diagnostics emitted before the transformation failed, including the terminating one.
    pub messages: Vec<Message>,
}
type Result<T> = std::result::Result<T, Error>;
fn error(code: impl Into<String>, message: impl Into<String>) -> Error {
    Error {
        failure: Default::default(),
        code: code.into(),
        message: message.into(),
        messages: vec![],
    }
}
fn unsupported(message: impl Into<String>) -> Error {
    error("UNSUPPORTED", message)
}
impl From<crate::BuildError> for Error {
    fn from(e: crate::BuildError) -> Self {
        error("XTDE0410", format!("{e:?}"))
    }
}

/// Entry point for compiling an in-memory XSLT 3.0 module.
pub struct Compiler;
#[derive(Debug, Default)]
pub struct Executable {
    program: std::sync::Arc<Program>,
}
#[derive(Debug)]
struct Function {
    is_abstract: bool,
    public: bool,
    cache: bool,
    fresh: bool,
    params: Vec<Binding>,
    result: Option<BindingType>,
    body: Vec<Instruction>,
}
#[derive(Debug)]
struct Accumulator {
    initial: Query,
    result: Option<BindingType>,
    rules: Vec<AccumulatorRule>,
}
#[derive(Debug)]
struct AccumulatorRule {
    end: bool,
    patterns: Vec<patterns::Pattern>,
    action: Initializer,
}
type AccumulatorNames = std::collections::HashSet<QName>;
fn value_name() -> QName {
    QName {
        uri: String::new(),
        local: "value".into(),
    }
}
#[derive(Debug)]
struct Key {
    composite: bool,
    collation: Collation,
    declarations: Vec<(Vec<patterns::Pattern>, Initializer)>,
}
#[derive(Debug, Default)]
struct Program {
    package: Option<std::sync::Arc<PackageScope>>,
    whitespace: whitespace::Rules,
    accumulators: HashMap<QName, Accumulator>,
    keys: HashMap<QName, Key>,
    functions: HashMap<(QName, usize), Function>,
    all_modes: templates::Rules,
    modes: HashMap<Mode, templates::Rules>,
    named: HashMap<QName, usize>,
    bodies: Vec<Vec<Instruction>>,
    default_mode: Mode,
    globals: Vec<Binding>,
    outputs: serialization::Definitions,
    sets: HashMap<QName, Vec<AttributeSet>>,
    schemas: std::sync::Arc<crate::schema::SchemaRegistry>,
}

#[derive(Default, Debug, Clone)]
pub struct Options {
    /// Disable dynamic XPath execution and use xsl:fallback when supplied.
    pub disable_evaluation: bool,
    /// Evaluate xsl:assert instructions. Disabled by default.
    pub enable_assertions: bool,
    /// Disable XPath index lookups for this run.
    pub scan: bool,
    /// Explicitly use #unnamed even when the module declares a default mode.
    pub unnamed_mode: bool,
    pub initial_mode: Option<QName>,
    pub initial_template: Option<QName>,
}

impl Executable {
    /// Compile XPath assertions against the same schema definitions as the stylesheet.
    pub fn result_context(&self) -> StaticContext {
        let mut context = StaticContext::default();
        context.schemas = self.program.schemas.clone();
        context
    }
}

/// Expanded names and XDM values supplied for one transformation.
#[derive(Default, Clone, Debug)]
pub struct Parameters<'a> {
    /// Explicit resource bindings for doc() and doc-available().
    pub documents: HashMap<String, Node<'a>>,
    /// Bytes for unparsed-text(), decoded only when requested.
    pub text_resources: HashMap<String, Vec<u8>>,
    /// Set when the initial match selection differs from the global context item.
    pub global_context: Option<Node<'a>>,
    /// Stylesheet parameters, visible to global initializers.
    pub global: HashMap<QName, Sequence<'a>>,
    /// Ordinary parameters for the initial template invocation.
    pub template: HashMap<QName, Sequence<'a>>,
    /// Tunnel parameters inherited by subsequent invocations.
    pub tunnel: HashMap<QName, Sequence<'a>>,
}

type Mode = Option<QName>;
#[derive(Debug)]
struct AnalyzeString {
    select: Query,
    regex: Vec<Segment>,
    flags: Vec<Segment>,
    matching: Vec<Instruction>,
    non_matching: Vec<Instruction>,
}
#[derive(Debug)]
struct Iteration {
    select: Query,
    params: Vec<Binding>,
    body: Vec<Instruction>,
    completion: Vec<Instruction>,
}
#[derive(Debug)]
struct MapEntry {
    key: Query,
    value: Initializer,
}
#[derive(Debug)]
enum Instruction {
    Abstract,
    Text(Vec<Segment>),
    Value(Query, Vec<Segment>),
    Number(Box<Number>),
    Map(Vec<Instruction>),
    MapEntry(Box<MapEntry>),
    ResultDocument(Box<Redirect>),
    Diagnostic(Box<Diagnostic>),
    Evaluate(Box<DynamicXPath>),
    Try(Box<Attempt>),
    SourceDocument(
        Vec<Segment>,
        Query,
        AccumulatorNames,
        bool,
        Vec<Instruction>,
    ),
    Bind(Box<Binding>),
    Sequence(Query),
    Block(Vec<Instruction>),
    Fork(Vec<Instruction>),
    Conditional(Vec<Instruction>),
    OnEmpty(Vec<Instruction>),
    OnNonEmpty(Vec<Instruction>),
    WherePopulated(Vec<Instruction>),
    Choose(Vec<(Query, Vec<Instruction>)>, Vec<Instruction>),
    AnalyzeString(Box<AnalyzeString>),
    Iterate(Box<Iteration>),
    NextIteration(Vec<Binding>),
    Break(Vec<Instruction>),
    ForEach(Query, Vec<Sort>, Vec<Instruction>),
    PerformSort(Initializer, Vec<Sort>),
    Merge(Box<Merge>),
    Group(Query, Box<Grouping>, Vec<Sort>, Vec<Instruction>),
    Apply(Option<Query>, Option<Mode>, Vec<Binding>, Vec<Sort>), // None retains the current mode
    Call(QName, Vec<Binding>),
    Resume(bool, Vec<Binding>),
    Literal(
        Tag,
        Vec<(Tag, Vec<Segment>)>,
        Vec<Instruction>,
        ElementOptions,
    ),
    Build(Box<Construction>),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Single,
    Multiple,
    Any,
}
const ERROR_LOCATION_VARS: [&str; 4] = ["module", "line-number", "column-number", "additional"];
const ERR: &str = "http://www.w3.org/2005/xqt-errors";

/// An emitted xsl:message or failed assertion, in evaluation order.
#[derive(Debug, Clone)]
pub struct Message {
    pub code: QName,
    pub terminate: bool,
    pub assertion: bool,
    /// Detached document node, including markup, comments and processing instructions.
    pub content: Node<'static>,
}
#[derive(Debug)]
struct Diagnostic {
    location: Option<std::sync::Arc<Location>>,
    test: Option<Query>,
    terminate: Vec<Segment>,
    code: Option<Vec<Segment>>,
    namespaces: Vec<(String, String)>,
    select: Option<Query>,
    body: Vec<Instruction>,
}
#[derive(Debug)]
struct DynamicXPath {
    xpath: Query,
    context: Option<Query>,
    namespaces: Option<Query>,
    params: Option<Query>,
    module_uri: String,
    arguments: Vec<Binding>,
    base: Option<Vec<Segment>>,
    schema: Vec<Segment>,
    result: Option<BindingType>,
    fallback: Option<Vec<Instruction>>,
    scope: Vec<(String, String)>,
    collation: Collation,
    cache: std::sync::Mutex<Option<(XPathKey, Query)>>,
}
#[derive(Debug, PartialEq)]
struct XPathKey {
    source: String,
    namespaces: Vec<(String, String)>,
    base: Option<String>,
    schema: bool,
}
#[derive(Debug)]
struct Attempt {
    body: Vec<Instruction>,
    handlers: Vec<Handler>,
    rollback: bool,
    location: Option<std::sync::Arc<Location>>,
}
#[derive(Debug)]
struct Handler {
    names: Vec<(Option<String>, Option<String>)>,
    body: Vec<Instruction>,
}
fn error_variable(local: &str) -> QName {
    QName {
        uri: ERR.into(),
        local: local.into(),
    }
}
#[derive(Debug)]
struct Redirect {
    location: Option<std::sync::Arc<Location>>,
    parameter_document: Option<(String, Vec<Segment>)>,
    href: Option<Vec<Segment>>,
    format: Option<Vec<Segment>>,
    namespaces: Vec<(String, String)>,
    properties: Vec<(String, Vec<Segment>)>,
    maps: Vec<QName>,
    validation: Validation,
    body: Vec<Instruction>,
}
#[derive(Debug)]
struct Number {
    value: Option<Query>,
    select: Option<Query>,
    level: Level,
    count: Vec<patterns::Pattern>,
    from: Vec<patterns::Pattern>,
    format: Vec<Segment>,
    start: Vec<Segment>,
    lang: Vec<Segment>,
    letter: Vec<Segment>,
    ordinal: Vec<Segment>,
    grouping: Option<(Vec<Segment>, Vec<Segment>)>,
}
#[derive(Debug)]
struct AttributeSet {
    streamable: bool,
    uses: Vec<QName>,
    body: usize,
}
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Validation {
    #[default]
    Preserve,
    Strip,
    Strict,
    Lax,
    Type(crate::schema::TypeId),
}
#[derive(Debug, Default)]
struct ElementOptions {
    validation: Validation,
    sets: Vec<QName>,
    inherit: bool,
    namespaces: Vec<(String, String)>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Constructor {
    Copy,
    CopyOf,
    Element,
    Attribute,
    Namespace,
    Comment,
    Pi,
    Document,
    Value,
}
#[derive(Debug)]
struct Construction {
    copy_accumulators: bool,
    temporary_content: bool,
    kind: Constructor,
    select: Option<Query>,
    body: Vec<Instruction>,
    name: Vec<Segment>,
    namespace: Option<Vec<Segment>>,
    separator: Option<Vec<Segment>>,
    options: ElementOptions,
    preserve: bool,
}
#[derive(Debug)]
enum Segment {
    Text(String),
    Expression(Query),
}
#[derive(Debug)]
struct Tag {
    uri: String,
    local: String,
    prefix: String,
}
impl From<Name<'_>> for Tag {
    fn from(n: Name<'_>) -> Self {
        Self {
            uri: n.uri.into(),
            local: n.local.into(),
            prefix: n.prefix.into(),
        }
    }
}
impl Tag {
    fn name(&self) -> Name<'_> {
        Name {
            uri: &self.uri,
            local: &self.local,
            prefix: &self.prefix,
        }
    }
}
fn children(doc: &Document, pre: usize) -> impl Iterator<Item = usize> + '_ {
    let table = doc.table();
    std::iter::successors(table.first_child(pre), move |&i| table.next_sibling(i))
}
fn focus<'a>(node: &Node<'a>, pos: usize, size: usize, scan: bool) -> DynamicContext<'a> {
    let mut ctx = DynamicContext::default();
    ctx.use_indexes(!scan);
    ctx.set_focus(Item::Node(node.clone()), pos, size)
        .expect("valid selected position");
    ctx
}
// Keep implementation gaps out of the standard error namespace. In
// particular, a wildcard error assertion must not accept a missing XPath feature.
fn query_error(e: crate::query::Error, expression: Option<&str>) -> Error {
    if e.code == crate::query::ErrorCode::Unsupported {
        return unsupported(e.message);
    }
    let message = match expression {
        Some(expr) => format!("{expr}: {e}"),
        None if e.payload.is_some() => e.message.clone(),
        None => e.to_string(),
    };
    let mut result = error(e.code_name(), message);
    result.failure = e.stylesheet_failure.map(|f| *f).unwrap_or_default();
    result.failure.payload = e.payload;
    result
}
fn xpath(sc: &StaticContext, expr: &str) -> Result<Query> {
    sc.compile(Language::XPath, expr)
        .map_err(|e| query_error(e, Some(expr)))
}
fn evaluate<'a>(q: &Query, ctx: &DynamicContext<'a>) -> Result<Vec<Item<'a>>> {
    q.evaluate(ctx).map_err(|e| {
        let mut err = query_error(e, None);
        if err.failure.location.is_none() {
            err.failure.location = q.xslt_location.clone();
        }
        err
    })
}

pub(crate) fn expanded_error(code: &str) -> QName {
    if let Some((uri, local)) = code.strip_prefix("Q{").and_then(|s| s.split_once('}')) {
        QName {
            uri: uri.into(),
            local: local.into(),
        }
    } else {
        error_variable(code)
    }
}

pub(crate) fn element_available(name: &QName) -> bool {
    name.uri == "http://www.w3.org/1999/XSL/Transform"
        && matches!(
            name.local.as_str(),
            "package"
                | "use-package"
                | "accept"
                | "expose"
                | "override"
                | "accumulator"
                | "accumulator-rule"
                | "analyze-string"
                | "attribute-set"
                | "character-map"
                | "decimal-format"
                | "function"
                | "import"
                | "import-schema"
                | "include"
                | "key"
                | "matching-substring"
                | "mode"
                | "namespace-alias"
                | "non-matching-substring"
                | "on-completion"
                | "on-empty"
                | "on-non-empty"
                | "where-populated"
                | "otherwise"
                | "output"
                | "output-character"
                | "param"
                | "preserve-space"
                | "sort"
                | "strip-space"
                | "stylesheet"
                | "template"
                | "transform"
                | "when"
                | "with-param"
                | "apply-imports"
                | "apply-templates"
                | "assert"
                | "attribute"
                | "break"
                | "call-template"
                | "catch"
                | "choose"
                | "comment"
                | "copy"
                | "copy-of"
                | "document"
                | "element"
                | "evaluate"
                | "fallback"
                | "for-each"
                | "for-each-group"
                | "fork"
                | "if"
                | "iterate"
                | "map"
                | "map-entry"
                | "merge"
                | "merge-source"
                | "merge-key"
                | "merge-action"
                | "message"
                | "namespace"
                | "next-iteration"
                | "next-match"
                | "number"
                | "perform-sort"
                | "processing-instruction"
                | "result-document"
                | "sequence"
                | "source-document"
                | "text"
                | "try"
                | "value-of"
                | "variable"
        )
}
