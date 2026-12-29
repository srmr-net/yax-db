//! Type tests inspect declared types. Function conversion may wrap callable values.
use super::{Arc, Bindings, ErrorCode, axes, functions, lazy, operators, parser, xdm};
use super::ErrorCode::{FOTY0013, XPDY0050, XPTY0004, XPTY0117};
use crate::query::{Atomic, Item, Sequence};
use parser::Test;

#[derive(Debug, Clone)]
pub(super) enum Operator {
    Instance(SequenceType),
    Treat(SequenceType),
    Declared(SequenceType),
    Cast {
        target: String,
        optional: bool,
        test: bool,
    },
}
#[derive(Debug, Clone)]
pub(super) enum SequenceType {
    Empty,
    Items(ItemType, Occurrence),
}
#[derive(Debug, Clone, Copy)]
pub(super) enum Occurrence {
    One,
    Optional,
    Many,
    NonEmpty,
}

#[derive(Debug, Clone)]
pub(super) enum ItemType {
    Any,
    Atomic(String),
    Schema(String, Vec<String>, Arc<crate::schema::SchemaRegistry>),
    Node(Box<Test>, Arc<crate::schema::SchemaRegistry>),
    Function(Category),
    Typed(Arc<Signature>),
    Map,
    Array,
    MapOf(Box<ItemType>, Box<SequenceType>),
    ArrayOf(Box<SequenceType>),
}

/// XQuery Update function assertions. An unannotated test is simple.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Category {
    #[default]
    Simple,
    Allowed,
    Required,
}
impl Category {
    pub fn accepts(self, updating: bool) -> bool {
        self == Self::Allowed || (self == Self::Required) == updating
    }
    fn subset(self, other: Self) -> bool {
        other == Self::Allowed || self == other
    }
}

#[derive(Debug, Clone)]
pub(super) struct Signature {
    pub category: Category,
    pub params: Vec<SequenceType>,
    pub result: SequenceType,
}

impl Signature {
    pub fn conforms_to(&self, expected: &Self) -> bool {
        // A substitute must accept every argument allowed by the expected
        // signature and return only values allowed by its result type.
        self.category.subset(expected.category)
            && self.params.len() == expected.params.len()
            && expected
                .params
                .iter()
                .zip(&self.params)
                .all(|(want, actual)| want.subtype_of(actual))
            && self.result.subtype_of(&expected.result)
    }
}

impl Occurrence {
    const ALLOW_ZERO: u8 = 1 << 0;
    const ALLOW_ONE: u8 = 1 << 1;
    const ALLOW_MANY: u8 = 1 << 2;

    // Bits indicate permitted lengths: zero, one, and two or more.
    fn lengths(self) -> u8 {
        match self {
            Self::One => Self::ALLOW_ONE,
            Self::Optional => Self::ALLOW_ZERO | Self::ALLOW_ONE,
            Self::Many => Self::ALLOW_ZERO | Self::ALLOW_ONE | Self::ALLOW_MANY,
            Self::NonEmpty => Self::ALLOW_ONE | Self::ALLOW_MANY,
        }
    }
}

fn node_subtype(actual: &Test, expected: &Test, registry: &crate::schema::SchemaRegistry) -> bool {
    use Test::{Any, Attribute, Document, Element, Pi};
    match (actual, expected) {
        (_, Any) | (Pi(_), Pi(None)) | (Document(_), Document(None)) => true,
        (Document(Some(a)), Document(Some(b))) => node_subtype(a, b, registry),
        (Element(_, _, true), Element(_, _, false)) => false,
        (Element(a, at, _), Element(b, bt, _)) | (Attribute(a, at), Attribute(b, bt)) => {
            (b.is_none() || a == b)
                && match (at.as_deref(), bt.as_deref()) {
                    (_, None | Some("anyType")) => true,
                    (Some(t), Some("anySimpleType")) => t != "anyType" && t != "untyped",
                    (Some(t), Some(w)) => {
                        t == w
                            || registry
                                .by_key(t)
                                .zip(registry.by_key(w))
                                .is_some_and(|(a, b)| registry.derives_from(a, b))
                            || !matches!(t, "anyType" | "anySimpleType" | "untyped")
                                && subtype(t, w)
                    }
                    _ => false,
                }
        }
        _ => actual == expected,
    }
}

impl ItemType {
    fn matches_atomic(&self, value: &xdm::Atomic) -> bool {
        match self {
            Self::Schema(_, members, _) => members.iter().any(|n| matches_atomic(value, n)),
            Self::Atomic(name) => matches_atomic(value, name),
            _ => false,
        }
    }
    pub(super) fn subtype_of(&self, target: &Self) -> bool {
        use ItemType::{Any, Array, ArrayOf, Atomic, Function, Map, MapOf, Node, Schema, Typed};
        match (self, target) {
            (_, Any) | (Map, Map) | (Array, Array) | (MapOf(..), Map) | (ArrayOf(_), Array) => true,
            (Function(a), Function(b)) => a.subset(*b),
            (Typed(a), Function(b)) => a.category.subset(*b),
            (Map | MapOf(..) | Array | ArrayOf(_), Function(b)) => b.accepts(false),
            (MapOf(k, v), MapOf(l, w)) => k.subtype_of(l) && v.subtype_of(w),
            (ArrayOf(a), ArrayOf(b)) => a.subtype_of(b),
            (Schema(_, members, registry), _) => members.iter().all(|key| {
                let mut name = key.clone();
                loop {
                    if Atomic(name.clone()).subtype_of(target) {
                        return true;
                    }
                    let Some(parent) = registry
                        .by_key(&name)
                        .and_then(|id| registry.definition(id)?.base)
                    else {
                        return false;
                    };
                    name = registry.annotation_key(parent);
                }
            }),
            (Atomic(a), Schema(_, members, _)) => members.iter().any(|b| subtype(a, b)),
            (Atomic(a), Atomic(b)) => subtype(a, b),
            (Node(a, registry), Node(b, _)) => node_subtype(a, b, registry),
            (Typed(a), Typed(b)) => a.conforms_to(b),
            (Map | MapOf(..) | Array | ArrayOf(_), Typed(b)) => {
                // Any atomic key is a valid map argument, including absent keys.
                // Missing keys return (), while invalid array positions raise an error.
                let key = if matches!(self, Map | MapOf(..)) {
                    "anyAtomicType"
                } else {
                    "integer"
                };
                b.category.accepts(false)
                    && b.params.len() == 1
                    && b.params[0]
                        .subtype_of(&SequenceType::Items(Atomic(key.into()), Occurrence::One))
                    && match self {
                        MapOf(_, value) => {
                            SequenceType::Empty.subtype_of(&b.result) && value.subtype_of(&b.result)
                        }
                        ArrayOf(member) => member.subtype_of(&b.result),
                        _ => SequenceType::any().subtype_of(&b.result),
                    }
            }
            _ => false,
        }
    }
}

impl SequenceType {
    pub fn any() -> Self {
        Self::Items(ItemType::Any, Occurrence::Many)
    }

    pub(super) fn subtype_of(&self, target: &Self) -> bool {
        // xs:error has no values. Its optional and zero-or-more forms
        // admit only the empty sequence.
        let normalize = |ty: &Self| match ty {
            Self::Items(ItemType::Atomic(t), size) if t == "error" => Some(size.lengths() & 1 != 0),
            _ => None,
        };
        if let Some(empty) = normalize(self) {
            return !empty || Self::Empty.subtype_of(target);
        }
        if let Some(empty) = normalize(target) {
            return empty && matches!(self, Self::Empty);
        }
        match (self, target) {
            (Self::Empty, Self::Empty) => true,
            (Self::Empty, Self::Items(_, size)) => size.lengths() & 1 != 0,
            (Self::Items(a, n), Self::Items(b, m)) => {
                n.lengths() & !m.lengths() == 0 && a.subtype_of(b)
            }
            _ => false,
        }
    }

    pub(super) fn matches(&self, items: &[Item<'_>]) -> bool {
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
            (ItemType::Any, _) => true,
            (ItemType::Function(category), Item::Function(f)) => category.accepts(f.is_updating()),
            (ItemType::MapOf(k, v), Item::Function(f)) => f.as_map().is_some_and(|m| {
                m.iter()
                    .all(|(key, value)| k.matches_atomic(key) && v.matches(value))
            }),
            (ItemType::ArrayOf(t), Item::Function(f)) => {
                f.as_array().is_some_and(|a| a.iter().all(|v| t.matches(v)))
            }
            (ItemType::Map, Item::Function(f)) => f.map_data().is_some(),
            (ItemType::Array, Item::Function(f)) => f.as_array().is_some(),
            (ItemType::Typed(signature), Item::Function(f)) => f.matches(signature),
            (ItemType::Node(test, _), Item::Node(n)) => axes::matches_kind(n, n.pre(), test, false),
            (_, Item::Atomic(value)) => target.matches_atomic(value),
            _ => false,
        })
    }
}

pub(super) fn matches_atomic(value: &Atomic, target: &str) -> bool {
    subtype(value.type_name(), target)
        || matches!(value, Atomic::Schema(s) if s.restrictions.iter().any(|x| x == target))
}

pub(super) fn subtype(mut actual: &str, target: &str) -> bool {
    if target == "anyAtomicType" {
        return true;
    }
    while actual != target {
        let Some(parent) = crate::schema::atomic_parent(actual) else {
            return false;
        };
        actual = parent;
    }
    true
}

pub(super) fn cast<'a>(
    items: Sequence<'a>,
    target: &str,
    optional: bool,
    ns: &Bindings,
) -> Result<Sequence<'a>, ErrorCode> {
    // Array atomization can yield zero, one or many values. Inspect only
    // the prefix needed to establish singleton cardinality.
    let mut expanded = lazy::Stream::items(items).atomizing();
    let Some(first) = expanded.next() else {
        return if optional { Ok(vec![]) } else { Err(XPTY0004) };
    };
    let value = first.map_err(|e| e.code)?.atomize()?;
    if let Some(second) = expanded.next() {
        second.map_err(|e| e.code)?.atomize()?;
        return Err(XPTY0004);
    }
    ns.construct(target, value)
        .map(|values| values.into_iter().map(Item::Atomic).collect())
}

impl Operator {
    pub(super) fn apply<'a>(
        &self,
        items: Sequence<'a>,
        ns: &Bindings,
    ) -> Result<Sequence<'a>, operators::Fault> {
        let boolean = |b| Ok(vec![Item::Atomic(Atomic::Boolean(b))]);
        match self {
            Self::Instance(target) => boolean(target.matches(&items)),
            Self::Treat(target) | Self::Declared(target) if target.matches(&items) => Ok(items),
            Self::Declared(_) => Err((XPTY0004, "value does not match declared variable type")),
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
    ns: &Arc<Bindings>,
) -> Result<Sequence<'a>, ErrorCode> {
    let Some(target) = target else {
        return Ok(values);
    };
    if let SequenceType::Items(ItemType::Typed(signature), _) = target {
        for item in &mut values {
            let Item::Function(f) = item else {
                return Err(XPTY0004);
            };
            *f = f.coerce(signature, ns)?;
        }
    }
    if let SequenceType::Items(item @ (ItemType::Atomic(name) | ItemType::Schema(name, ..)), _) =
        target
    {
        if let std::borrow::Cow::Owned(flat) = functions::collections::expand(&values) {
            values = flat
        }
        if values.iter().any(|v| !matches!(v, Item::Atomic(_))) {
            let mut atoms = Vec::with_capacity(values.len());
            for v in values {
                atoms.extend(v.atomized_values()?.into_iter().map(Item::Atomic));
            }
            values = atoms;
        }
        for slot in &mut values {
            let value = slot.atomize()?;
            let actual = value.type_name();
            if matches_atomic(&value, name)
                || matches!(item, ItemType::Schema(_, members, _) if members.iter().any(|m| matches_atomic(&value, m)))
            {
                continue;
            }
            if actual == "untypedAtomic"
                && let ItemType::Schema(_, members, registry) = item
                && members.iter().any(|n| registry.namespace_sensitive(n))
            {
                return Err(XPTY0117);
            }
            let cast_to = match (actual, name.as_str()) {
                ("untypedAtomic", "QName" | "NOTATION") => return Err(XPTY0117),
                ("untypedAtomic", "numeric") => "double",
                ("untypedAtomic", name) => name,
                ("anyURI", "string") => "string",
                ("float", "double") => "double",
                (_, n @ ("float" | "double")) if subtype(actual, "decimal") => n,
                _ => return Err(XPTY0004),
            };
            let mut converted = ns.construct(cast_to, value)?;
            if converted.len() != 1 {
                return Err(XPTY0004);
            }
            *slot = Item::Atomic(converted.remove(0));
        }
    }
    if target.matches(&values) {
        Ok(values)
    } else {
        Err(XPTY0004)
    }
}
