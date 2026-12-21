//! Sequence type matching never atomizes nodes. Only casts and XML Schema
//! constructors apply atomization and conversion.
use super::*;
use parser::Test;

#[derive(Debug)]
pub(super) enum Operator {
    Instance(SequenceType),
    Treat(SequenceType),
    Cast {
        target: String,
        optional: bool,
        test: bool,
    },
}
#[derive(Debug)]
pub(super) enum SequenceType {
    Empty,
    Items(ItemType, Occurrence),
}
#[derive(Debug)]
pub(super) enum Occurrence {
    One,
    Optional,
    Many,
    NonEmpty,
}

#[derive(Debug)]
pub(super) enum ItemType {
    Any,
    Atomic(String),
    Node(Box<Test>),
    Function,
    // Neither map(*) nor array(*) matches a named function.
    MapOrArray,
}

impl SequenceType {
    fn matches(&self, items: &[Item<'_>]) -> bool {
        let Self::Items(target, size) = self else {
            return items.is_empty();
        };
        let fits = match size {
            Occurrence::One => items.len() == 1,
            Occurrence::Optional => items.len() <= 1,
            Occurrence::Many => true,
            Occurrence::NonEmpty => !items.is_empty(),
        };
        fits && items.iter().all(|item| match (target, item) {
            (ItemType::Any, _) | (ItemType::Function, Item::Function(_)) => true,
            (ItemType::Node(test), Item::Node(n)) => {
                axes::matches_kind(n.document(), n.pre(), test, false)
            }
            (ItemType::Atomic(name), Item::Atomic(value)) => subtype(value.type_name(), name),
            _ => false,
        })
    }
}

fn subtype(mut actual: &str, target: &str) -> bool {
    if target == "anyAtomicType" {
        return true;
    }
    while actual != target {
        actual = match actual {
            "byte" => "short",
            "short" => "int",
            "int" => "long",
            "unsignedByte" => "unsignedShort",
            "unsignedShort" => "unsignedInt",
            "unsignedInt" => "unsignedLong",
            "positiveInteger" | "unsignedLong" => "nonNegativeInteger",
            "negativeInteger" => "nonPositiveInteger",
            "long" | "nonPositiveInteger" | "nonNegativeInteger" => "integer",
            "integer" => "decimal",
            "decimal" | "double" | "float" => "numeric",
            "ID" | "IDREF" | "ENTITY" => "NCName",
            "NCName" => "Name",
            "NMTOKEN" | "Name" | "language" => "token",
            "token" => "normalizedString",
            "normalizedString" => "string",
            "dateTimeStamp" => "dateTime",
            "yearMonthDuration" | "dayTimeDuration" => "duration",
            _ => return false,
        }
    }
    true
}

pub(super) fn cast<'a>(
    items: Sequence<'a>,
    target: &str,
    optional: bool,
    ns: &HashMap<String, String>,
) -> Result<Sequence<'a>, ErrorCode> {
    match items.as_slice() {
        [] if optional => Ok(vec![]),
        [item] => schema::construct(target, item.atomize()?, ns)
            .map(|values| values.into_iter().map(Item::Atomic).collect()),
        _ => Err(XPTY0004),
    }
}

impl Operator {
    pub(super) fn apply<'a>(
        &self,
        items: Sequence<'a>,
        ns: &HashMap<String, String>,
    ) -> Result<Sequence<'a>, operators::Fault> {
        let boolean = |b| Ok(vec![Item::Atomic(Atomic::Boolean(b))]);
        match self {
            Self::Instance(target) => boolean(target.matches(&items)),
            Self::Treat(target) if target.matches(&items) => Ok(items),
            Self::Treat(_) => Err((XPDY0050, "value does not match required sequence type")),
            Self::Cast {
                target,
                optional,
                test,
            } => {
                let result = cast(items, target, *optional, ns);
                if *test && !matches!(result, Err(FOTY0013)) {
                    boolean(result.is_ok())
                } else {
                    result.map_err(|code| (code, "cannot cast to requested type"))
                }
            }
        }
    }
}

/// Function conversion atomizes for atomic targets, then permits untyped
/// conversion, numeric promotion and anyURI to string promotion only.
pub(super) fn convert<'a>(
    mut values: Sequence<'a>,
    target: Option<&SequenceType>,
    ns: &HashMap<String, String>,
) -> Result<Sequence<'a>, ErrorCode> {
    let Some(target) = target else {
        return Ok(values);
    };
    if let SequenceType::Items(ItemType::Atomic(name), _) = target {
        for item in &mut values {
            let value = item.atomize()?;
            let actual = value.type_name();
            if subtype(actual, name) {
                *item = Item::Atomic(value);
                continue;
            }
            let cast_to = match (actual, name.as_str()) {
                ("untypedAtomic", "numeric") => "double",
                ("untypedAtomic", name) => name,
                ("anyURI", "string") => "string",
                ("float", "double") => "double",
                (_, n @ ("float" | "double")) if subtype(actual, "decimal") => n,
                _ => return Err(XPTY0004),
            };
            let mut converted = schema::construct(cast_to, value, ns)?;
            if converted.len() != 1 {
                return Err(XPTY0004);
            }
            *item = Item::Atomic(converted.remove(0));
        }
    }
    if target.matches(&values) {
        Ok(values)
    } else {
        Err(XPTY0004)
    }
}
