//! Experimental shared XPath and XQuery subset. Unsupported expressions
//! return diagnostics. Use [Document::query] for native XPath string results.
mod axes;
mod streamability;
pub(crate) use streamability::{Batch, Posture, RecordSplit, Reduction, Sweep, Usage, Window};
mod collation;
mod construct;
mod decimal_format;
mod dynamic_context;
mod error;
mod eval;
mod icu;
use crate::atomic::{CastError, construct as schema, integer};
mod lazy;
pub(crate) use collation::Collation;
pub(crate) use dynamic_context::{Group, MergeGroup};
pub(crate) use decimal_format::zero as decimal_zero;
pub(crate) use functions::{compile_regex, integer_picture, numbering_integer, optional_string, resolve_uri};
pub(crate) use functions::{atomic_equal, compare_keys, group_bucket, stable_order};
pub(crate) use decimal_format::DecimalFormats;
use lazy::Stored;
pub use num_bigint::BigInt;
mod function_item;
mod functions;
pub(crate) use functions::{Serialization, flatten_arrays, map_key, merge_maps};
mod map;
pub use function_item::FunctionItem;
mod types;
pub mod update;
pub(crate) mod validation;
const XS: &str = "http://www.w3.org/2001/XMLSchema";
mod lexer;
mod operators;
use crate::NameIndex;
use std::sync::{Arc, OnceLock};
// A closure may outlive its defining query and share a large bound sequence
// with many other closures. Clone the values only when evaluating a variable.
type Variables<'a> = Arc<HashMap<QName, Stored<'a>>>;
type Locals<'q, 'a> = Vec<(&'q QName, Stored<'a>)>;
mod modules;
mod parser;
mod static_context;
mod xdm;
use crate::{Document, NameKind};
use parser::{Expr, Kind, Step};
use std::collections::HashMap;

pub use xdm::*;

const MATH_NS: &str = "http://www.w3.org/2005/xpath-functions/math";
const MAP_NS: &str = "http://www.w3.org/2005/xpath-functions/map";
const ARRAY_NS: &str = "http://www.w3.org/2005/xpath-functions/array";
const FN: &str = "http://www.w3.org/2005/xpath-functions";
pub(super) const STACK_RED_ZONE: usize = 512 * 1024;
pub(super) const STACK_GROW_SIZE: usize = 2 * 1024 * 1024;
const MAX_TIMEZONE_MINUTES: i16 = 840;
const ZERO_F64: f64 = 0.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    XPath,
    XQuery,
}

/// Local names in <http://www.w3.org/2005/xqt-errors>. Unsupported is

pub use dynamic_context::{DynamicContext, Stylesheet};
pub(crate) use dynamic_context::ErrorValues;
use dynamic_context::{
    ErrorValue, Evaluation, Module, Resources, TextResource, TextResolver,
};
pub use error::{Error, ErrorCode, ErrorPhase};
pub use static_context::StaticContext;
use static_context::{Bindings, CopyNamespaces, default_schemas, resolve_eqname};

/// A parsed expression with expanded names, reusable across snapshots.
#[derive(Debug, Clone)]
pub struct Query {
    pub(crate) package: Option<Arc<crate::xslt::PackageScope>>,
    pub(crate) xslt_location: Option<Arc<crate::xslt::Location>>,
    schemas: Arc<crate::schema::SchemaRegistry>,
    language: Language,
    libraries: Arc<[Query]>,
    declarations: Arc<parser::Declarations>,
    copy_namespaces: CopyNamespaces,
    base_uri: Option<Arc<str>>,
    collation: Collation,
    pub(crate) formats: Arc<DecimalFormats>,
    source: Arc<str>,
    expr: Arc<Expr>,
    externals: Arc<parser::Externals>,
    namespaces: Arc<Bindings>,
}
impl Query {
    pub fn xpath(source: &str) -> Result<Self, Error> {
        StaticContext::default().compile(Language::XPath, source)
    }
    pub fn xquery(source: &str) -> Result<Self, Error> {
        StaticContext::default().compile(Language::XQuery, source)
    }
    pub fn evaluate<'a>(&self, context: &DynamicContext<'a>) -> Result<Sequence<'a>, Error> {
        let values = Arc::default();
        let context = self.prepare(context, &values)?;
        let mut items = self.eval(&self.expr, &context, &mut Vec::new())?;
        if let Some(graph) = context.module.as_ref().and_then(|m| m.links.owner.as_ref()) {
            modules::retain(&mut items, graph);
        }
        Ok(items)
    }

    /// Serialize an evaluated sequence with this main module's output parameters.
    pub fn serialize_result(
        &self,
        items: &[Item<'_>],
        context: &DynamicContext<'_>,
    ) -> Result<String, Error> {
        functions::serialize_query(items, self, context, false)
            .map_err(|(code, message)| Error::new(&self.source, self.expr.offset, code, message))
    }

    // qual:api
    /// Evaluate and serialize using the declared method (XML by default).
    pub fn evaluate_serialized(&self, context: &DynamicContext<'_>) -> Result<String, Error> {
        self.serialize_result(&self.evaluate(context)?, context)
    }

    /// Evaluate with the declared output encoding and byte order mark.
    pub fn evaluate_bytes(&self, context: &DynamicContext<'_>) -> Result<Vec<u8>, Error> {
        functions::serialize_bytes(&self.evaluate(context)?, self, context)
            .map_err(|(code, message)| Error::new(&self.source, self.expr.offset, code, message))
    }

    // qual:api
    /// Legacy fragment output omits the XML declaration by default.
    pub fn evaluate_xml(&self, context: &DynamicContext<'_>) -> Result<String, Error> {
        functions::serialize_query(&self.evaluate(context)?, self, context, true)
            .map_err(|(code, message)| Error::new(&self.source, self.expr.offset, code, message))
    }

}

/// XPath effective boolean value, or None when the sequence has no defined EBV.
pub fn effective_boolean(items: &[Item<'_>]) -> Option<bool> {
    Some(match items {
        [] => false,
        [Item::Node(_), ..] => true,
        [Item::Atomic(a)] => match a.primitive() {
            Atomic::String(s) | Atomic::UntypedAtomic(s) => !s.is_empty(),
            Atomic::Boolean(b) => *b,
            Atomic::Integer(n) => *n != 0,
            Atomic::BigInteger(n) => n != &BigInt::ZERO,
            Atomic::Decimal(n) => !n.is_zero(),
            Atomic::Double(n) => *n != ZERO_F64 && !n.is_nan(),
            Atomic::QName(_) | Atomic::Schema(_) => return None,
        },
        _ => return None,
    })
}

impl Document {
    // qual:api
    /// Evaluate the shared typed XPath subset against this snapshot.
    pub fn query_typed(&self, source: &str) -> Result<Sequence<'_>, Error> {
        Query::xpath(source)?.evaluate(&DynamicContext::document(self))
    }
}

// Compiled host-language bindings share XPath's sequence types and function conversion.
#[derive(Debug)]
pub(crate) struct BindingType(types::SequenceType, Arc<Bindings>);
impl BindingType {
    pub(crate) fn equivalent(a: &Option<Self>, b: &Option<Self>) -> bool {
        let any = types::SequenceType::any();
        let a = a.as_ref().map_or(&any, |t| &t.0);
        let b = b.as_ref().map_or(&any, |t| &t.0);
        a.subtype_of(b) && b.subtype_of(a)
    }
    pub(crate) fn compile(sc: &StaticContext, source: &str) -> Result<Self, Error> {
        Ok(Self(
            parser::parse_type(source, sc)?,
            Arc::new(Bindings {
                prefixes: sc.namespaces.clone(),
                schemas: sc.schemas.clone(),
            }),
        ))
    }
    pub(crate) fn matches_node(&self, node: &Node<'_>) -> bool {
        self.0.matches(&[Item::Node(node.clone())])
    }
    pub(crate) fn allows_empty(&self) -> bool {
        self.0.matches(&[])
    }
    pub(crate) fn convert<'a>(&self, values: Sequence<'a>) -> Result<Sequence<'a>, ErrorCode> {
        types::convert(values, Some(&self.0), &self.1)
    }
}
impl Query {
    pub(crate) fn key_pattern_head(&self) -> bool {
        let mut expr = self.expr.as_ref();
        while let Kind::Filter(input, _) = &expr.kind {
            expr = input;
        }
        matches!(&expr.kind, Kind::Call(name, args) if name == "xslt:key"
            && args.len() == 2
            && args.iter().all(|arg| matches!(arg.kind, Kind::Literal(_) | Kind::Variable(_))))
    }

    pub(crate) fn external_names(&self) -> impl Iterator<Item = &QName> {
        self.externals.iter().map(|(name, _)| name)
    }
}
impl Node<'_> {
    pub(crate) fn copied(&self, preserve: bool) -> Result<Node<'static>, ErrorCode> {
        let mut copy = construct::copy_root(self, CopyNamespaces { preserve, inherit: true })?;
        if let Some(types) = &self.types {
            let mut mapped = crate::schema::Validated::default();
            mapped.copy_range(types, self.pre(), copy.pre(), copy.document().table().records().len() - copy.pre());
            copy = copy.with_types(mapped.into());
        }
        Ok(copy)
    }

    pub(crate) fn copy_into(
        &self,
        builder: &mut crate::DocumentBuilder,
        preserve: bool,
        inherit: bool,
    ) -> Result<(), crate::BuildError> {
        construct::copy_with_defaults(
            builder,
            (self.document(), self.pre()),
            CopyNamespaces { preserve, inherit },
            None,
            None,
        )
    }
}
