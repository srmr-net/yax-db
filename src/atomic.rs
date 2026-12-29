//! Shared XSD atomic values, lexical constructors, temporal operations, and
//! value comparisons used by both `schema` and `query`.
pub(crate) mod compare;
pub(crate) mod construct;
pub(crate) mod integer;

pub(crate) use num_bigint::BigInt;
pub use rust_decimal::Decimal;
use std::collections::HashMap;

pub(crate) const ZERO_F64: f64 = 0.0;

/// Error codes produced by atomic lexical casting, temporal arithmetic, and
/// value comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastError {
    FOAR0001,
    FOAR0002,
    FOCA0001,
    FOCA0002,
    FOCA0005,
    FODT0001,
    FODT0002,
    FODT0003,
    FONS0004,
    FORG0001,
    FORG0006,
    FORG0008,
    FORG0010,
    XPTY0004,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QName {
    pub uri: String,
    pub local: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Atomic {
    String(String),
    UntypedAtomic(String),
    Integer(i64),
    BigInteger(BigInt),
    Decimal(Decimal),
    Double(f64),
    Boolean(bool),
    QName(QName),
    /// Schema values retain their dynamic type and canonical lexical form.
    Schema(SchemaValue),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaValue {
    pub(crate) name: String,
    pub(crate) restrictions: std::sync::Arc<[String]>,
    pub(crate) lexical: String,
    pub(crate) primitive: Option<Box<Atomic>>,
}

impl Atomic {
    /// XML Schema local type name, including derived types.
    pub fn type_name(&self) -> &str {
        match self {
            Self::String(_) => "string",
            Self::UntypedAtomic(_) => "untypedAtomic",
            Self::Integer(_) | Self::BigInteger(_) => "integer",
            Self::Decimal(_) => "decimal",
            Self::Double(_) => "double",
            Self::Boolean(_) => "boolean",
            Self::QName(_) => "QName",
            Self::Schema(s) => &s.name,
        }
    }

    pub(crate) fn restricted(self, names: std::sync::Arc<[String]>) -> Self {
        let mut atom = if matches!(self, Self::Schema(_)) {
            self
        } else {
            let name = self.type_name().to_owned();
            construct::derived(&name, self.string_value(), Some(self))
        };
        if let Self::Schema(s) = &mut atom {
            s.restrictions = names;
        }
        atom
    }

    pub fn primitive(&self) -> &Self {
        if let Self::Schema(s) = self
            && let Some(value) = s.primitive.as_deref()
        {
            return value;
        }
        self
    }

    pub(crate) fn into_primitive(self) -> Self {
        match self {
            Self::Schema(SchemaValue {
                primitive: Some(v), ..
            }) => *v,
            other => other,
        }
    }

    pub fn string_value(&self) -> String {
        const SCIENTIFIC_MIN: f64 = 1e-6;
        const SCIENTIFIC_MAX: f64 = 1e6;
        match self {
            Self::String(s) | Self::UntypedAtomic(s) => s.clone(),
            Self::Integer(n) => n.to_string(),
            Self::BigInteger(n) => n.to_string(),
            Self::Decimal(n) => n.normalize().to_string(),
            Self::Boolean(b) => b.to_string(),
            Self::Double(n) if n.is_infinite() => {
                if n.is_sign_negative() { "-INF" } else { "INF" }.into()
            }
            Self::Double(n)
                if n.is_finite()
                    && *n != ZERO_F64
                    && !(SCIENTIFIC_MIN..SCIENTIFIC_MAX).contains(&n.abs()) =>
            {
                let fmt = format!("{n:E}");
                if let Some((m, e)) = fmt.split_once('E') {
                    format!("{m}{}E{e}", if m.contains('.') { "" } else { ".0" })
                } else {
                    fmt
                }
            }
            Self::Double(n) => n.to_string(),
            Self::Schema(s) => s.lexical.clone(),
            Self::QName(n) => n.local.clone(),
        }
    }
}

/// Parse a lexical value into a built-in XSD atomic value.
pub(crate) fn schema_value(
    local: &str,
    text: &str,
    ns: &HashMap<String, String>,
) -> Option<Atomic> {
    construct::construct(local, Atomic::String(text.into()), ns)
        .ok()?
        .pop()
}

/// Compare two atomic values using XSD facet ordering and codepoint collation.
pub(crate) fn schema_compare(op: &str, left: &Atomic, right: &Atomic) -> bool {
    // Partial calendar types have ordered XSD facets even though XPath
    // does not expose their ordering through lt/gt.
    if let (Atomic::Schema(x), Atomic::Schema(y)) = (left, right)
        && matches!(
            x.name.as_str(),
            "gDay" | "gMonth" | "gMonthDay" | "gYear" | "gYearMonth"
        )
        && x.name == y.name
        && let Ok(order) = construct::temporal::compare("facet", x, y, 0)
    {
        return match op {
            "eq" => order.is_eq(),
            "lt" => order.is_lt(),
            "le" => order.is_le(),
            "gt" => order.is_gt(),
            "ge" => order.is_ge(),
            _ => false,
        };
    }
    compare::compare(
        op,
        left.clone(),
        right.clone(),
        compare::CompareOptions {
            general: false,
            tz: 0,
        },
        str::cmp,
    )
    .unwrap_or(false)
}
