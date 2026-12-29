use super::lexer::{Token, lex};
use super::{ARRAY_NS, Arc, Collation, CopyNamespaces, Error, ErrorCode, FN, HashMap, Language, MAP_NS, MATH_NS, OnceLock, STACK_GROW_SIZE, STACK_RED_ZONE, StaticContext, XS, functions, modules, resolve_eqname, schema, types, update, validation};
use super::ErrorCode::{XPST0003, XPST0081, XQST0070};
use crate::query::{Atomic, QName};
use rust_decimal::Decimal;
use crate::import::ncname;
pub(super) mod control;
mod declarations;
pub(super) mod direct;
mod expr;
mod flwor;
mod imports;
mod path;
mod primary;
mod prolog;
mod type_expr;
mod updates;
pub(super) use prolog::parse;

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
impl Step {
    pub(super) fn descendant_any() -> Self {
        Self {
            deep: false,
            axis: Axis::DescendantOrSelf,
            test: Test::Any,
            predicates: vec![],
        }
    }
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


pub(super) type Externals = Vec<(QName, usize)>;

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
    fn require_keyword(&mut self, keyword: &str, msg: &str) -> Result<(), Error> {
        if self.take(keyword) {
            Ok(())
        } else {
            Err(self.coded(XPST0003, msg))
        }
    }
    fn keyword_flag(&mut self, yes: &str, no: &str, msg: &str) -> Result<bool, Error> {
        let value = match self.peek() {
            t if t == yes => true,
            t if t == no => false,
            _ => return Err(self.coded(XPST0003, msg)),
        };
        self.pos += 1;
        Ok(value)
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
}
