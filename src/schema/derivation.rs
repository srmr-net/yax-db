//! Component constraints checked after all forward references and cycles are resolved.
use super::{Declaration, HashMap, NamespaceConstraint, Particle, Process, QName, SchemaError, SchemaRegistry, Term, TypeDefinition, TypeId, Wildcard, XSD, name};
use crate::atomic::{Atomic, schema_compare};
use SchemaError::Invalid;
use std::collections::HashSet;
pub(super) const RESTRICTION: u8 = 1;
pub(super) const EXTENSION: u8 = 2;
pub(super) const LIST: u8 = 4;
pub(super) const UNION: u8 = 8;
pub(super) const SUBSTITUTION: u8 = 16;
type Result<T> = std::result::Result<T, SchemaError>;

pub(super) fn methods(text: Option<&str>, allowed: u8, default: u8) -> Result<u8> {
    let Some(text) = text else {
        return Ok(default & allowed);
    };
    if text.trim() == "#all" {
        return Ok(allowed);
    }
    let mut flags = 0;
    for token in text.split_whitespace() {
        let method = match token {
            "extension" => EXTENSION,
            "restriction" => RESTRICTION,
            "list" => LIST,
            "union" => UNION,
            "substitution" => SUBSTITUTION,
            _ => 0,
        };
        if method & allowed == 0 {
            return Err(Invalid(format!("invalid derivation method {token}")));
        }
        flags |= method;
    }
    Ok(flags)
}

impl SchemaRegistry {
    pub(super) fn permitted(&self, mut id: TypeId, base: TypeId, blocked: u8) -> bool {
        loop {
            if id == base {
                return true;
            }
            let t = &self.types[id.0];
            let Some(parent) = t.base else { return false };
            let method = if t.method == 0 { RESTRICTION } else { t.method };
            if method & blocked != 0 {
                return false;
            }
            id = parent;
        }
    }

    pub(super) fn simple_subtype(&self, id: TypeId, base: TypeId) -> bool {
        let mut pending = vec![base];
        let mut seen = HashSet::new();
        while let Some(parent) = pending.pop() {
            if !seen.insert(parent) {
                continue;
            }
            if self.permitted(id, parent, EXTENSION) {
                return true;
            }
            pending.extend(&self.types[parent.0].union_members);
        }
        false
    }

    fn chain(&self, id: TypeId) -> impl Iterator<Item = &TypeDefinition> {
        std::iter::successors(Some(&self.types[id.0]), |t| {
            t.base.map(|id| &self.types[id.0])
        })
    }

    pub(super) fn check_derivations(&self, start: usize) -> Result<()> {
        let any = self.names[&name(XSD, "anyType")];
        for t in &self.types[start..] {
            let Some(parent) = t.base else { continue };
            let base = &self.types[parent.0];
            let invalid = |msg: &str| Invalid(format!("{msg} for {:?}", t.name));
            if base.exclusions & t.method != 0 {
                return Err(invalid("base type is final"));
            }
            if !t.complex
                && t.method == RESTRICTION
                && (parent == self.names[&name(XSD, "anySimpleType")]
                    || parent == self.names[&name(XSD, "anyAtomicType")])
            {
                return Err(invalid(
                    "abstract simple base cannot be restricted directly",
                ));
            }
            if let Some(item) = t.list_item {
                let mut todo = vec![item];
                let mut seen = HashSet::new();
                while let Some(id) = todo.pop() {
                    if !seen.insert(id) {
                        continue;
                    }
                    if self.types[id.0].exclusions & LIST != 0 {
                        return Err(invalid("list derivation prohibited"));
                    }
                    for def in self.chain(id) {
                        if def.list_item.is_some() {
                            return Err(invalid("list item may not contain lists"));
                        }
                        todo.extend(&def.union_members);
                    }
                }
            }
            if t.union_members
                .iter()
                .any(|id| self.types[id.0].exclusions & UNION != 0)
            {
                return Err(invalid("union derivation prohibited"));
            }
            if let Some(item) = t.inline_value {
                let value_base = std::iter::successors(Some(parent), |id| self.types[id.0].base)
                    .find_map(|id| {
                        let def = &self.types[id.0];
                        def.inline_value.or((!def.complex).then_some(id))
                    });
                // A restriction may replace emptiable mixed content with an
                // inline simple type. The effective particle is checked below.
                let mixed_base = base.mixed && t.simple_content && t.method == RESTRICTION;
                if !mixed_base && value_base.is_none_or(|id| !self.simple_subtype(item, id)) {
                    return Err(invalid(
                        "inline simple content does not restrict base value type",
                    ));
                }
            }
            if t.simple_content {
                if t.mixed
                    || t.content.is_some()
                    || (base.complex && !base.simple_content
                        && !(base.mixed && t.method == RESTRICTION && t.inline_value.is_some()))
                    || (!base.complex && t.method == RESTRICTION)
                {
                    return Err(invalid("illegal simple content derivation"));
                }
            } else if t.complex && base.simple_content {
                return Err(invalid("complex content derived from simple content"));
            }
            self.check_facets(t, t.inline_value.unwrap_or(parent))?;
            if !t.complex {
                continue;
            }
            let restriction = t.method == RESTRICTION;
            let mut effective = HashMap::new();
            let mut wildcards = vec![];
            let mut inherit_wildcards = true;
            let mut parts = vec![];
            let mut inherit = true;
            let mut mixed = false;
            for ancestor in self.chain(parent).take_while(|a| a.complex) {
                for a in &ancestor.attributes {
                    effective.entry(&a.name).or_insert(a);
                }
                if inherit_wildcards {
                    wildcards.extend(ancestor.attribute_wildcard.iter());
                    inherit_wildcards = ancestor.method != RESTRICTION;
                }
                if inherit {
                    parts.extend(ancestor.content.iter().cloned());
                    mixed |= ancestor.mixed;
                    inherit = !ancestor.restrict_content;
                }
            }
            for a in &t.attributes {
                if a.prohibited && (!restriction || a.default.is_some() || a.fixed.is_some()) {
                    return Err(invalid("invalid prohibited attribute"));
                }
                if let Some(b) = effective.get(&a.name).filter(|b| !b.prohibited) {
                    if !restriction
                        || (b.required && !a.required)
                        || (!a.prohibited && !self.compatible(a, b))
                    {
                        return Err(invalid("incompatible inherited attribute"));
                    }
                } else if restriction
                    && parent != any
                    && !a.prohibited
                    && !wildcards.iter().any(|w| w.accepts(&a.name.uri))
                {
                    return Err(invalid("restriction introduces an attribute"));
                }
                effective.insert(&a.name, a);
            }
            if effective
                .values()
                .filter(|d| {
                    !d.prohibited && self.derives_from(d.type_id, self.names[&name(XSD, "ID")])
                })
                .count()
                > 1
            {
                return Err(invalid("multiple ID attributes"));
            }
            for a in &t.attributes {
                self.check_constraint(a)?;
            }
            // A single expanded name may not acquire conflicting types
            // at different positions of an extended content model.
            let mut declared = HashMap::new();
            let mut pending: Vec<_> = t.content.iter().collect();
            if !restriction {
                pending.extend(&parts);
            }
            while let Some(part) = pending.pop() {
                match &part.term {
                    Term::Element(d) => {
                        self.check_constraint(d)?;
                        if declared
                            .insert(&d.name, d.type_id)
                            .is_some_and(|id| id != d.type_id)
                        {
                            return Err(invalid("inconsistent element declarations"));
                        }
                    }
                    Term::Choice(v) | Term::All(v) | Term::Sequence(v) => pending.extend(v),
                    Term::Any(_) => (),
                }
            }
            // The effective extension sequence begins with its base model.
            // Parts are already collected from the immediate base backwards.
            if restriction {
                self.check_sequence(t.content.iter(), vec![])?;
            } else {
                self.check_sequence(t.content.iter().chain(parts.iter()), vec![])?;
            }
            if parent == any {
                continue;
            }
            if restriction {
                if let Some(w) = &t.attribute_wildcard
                    && !wildcards.iter().any(|b| w.subset(b))
                {
                    return Err(invalid("weakened attribute wildcard"));
                }
                if t.mixed && !mixed {
                    return Err(invalid("restriction introduces mixed content"));
                }
                parts.reverse();
                let model = Particle {
                    min: 1,
                    max: Some(1),
                    term: Term::Sequence(parts),
                };
                if let Some(content) = &t.content {
                    if !self.restricts(content, &model) {
                        return Err(invalid("invalid particle restriction"));
                    }
                } else if !model.nullable() {
                    return Err(invalid("restriction omits required content"));
                }
            } else if !parts.is_empty() && t.content.is_some() && mixed != t.mixed {
                return Err(invalid("incompatible extension content"));
            }
        }
        for d in self.elements.values().chain(self.attributes.values()) {
            self.check_constraint(d)?;
        }
        Ok(())
    }
    fn check_constraint(&self, d: &Declaration) -> Result<()> {
        if let Some(v) = d.fixed.as_ref().or(d.default.as_ref()) {
            let t = &self.types[d.type_id.0];
            if self.derives_from(d.type_id, self.names[&name(XSD, "ID")]) {
                return Err(Invalid("ID cannot have a value constraint".into()));
            }
            if t.complex && !t.simple_content {
                if d.type_id != self.names[&name(XSD, "anyType")]
                    && (!t.mixed || t.content.as_ref().is_some_and(|p| !p.nullable()))
                {
                    return Err(Invalid(
                        "value constraint requires simple or emptiable mixed content".into(),
                    ));
                }
            } else {
                self.value(d.type_id, v, &d.namespaces).map_err(|e| {
                    Invalid(format!("invalid value constraint for {:?}: {e}", d.name))
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn compatible(&self, a: &Declaration, b: &Declaration) -> bool {
        a.name == b.name
            && (!a.nillable || b.nillable)
            && (a.block & b.block) == b.block
            && self.simple_subtype(a.type_id, b.type_id)
            && b.fixed.as_ref().is_none_or(|s| {
                a.fixed.as_ref().is_some_and(|v| {
                    v == s
                        || self
                            .value(b.type_id, s, &b.namespaces)
                            .ok()
                            .zip(self.value(a.type_id, v, &a.namespaces).ok())
                            .is_some_and(|(x, y)| x.equal(&y))
                })
            })
    }

    pub(super) fn restricts(&self, a: &Particle, b: &Particle) -> bool {
        use Term::{All, Any, Choice, Element, Sequence};
        let a = a.simplify();
        let b = b.simplify();
        if a.max == Some(0) {
            return b.nullable();
        }
        if let Any(w) = &b.term {
            let (min, max) = a.range();
            return min >= b.min && fits(max, b.max) && a.within(w);
        }
        if let Choice(bs) = &b.term
            && !matches!(a.term, Choice(_))
        {
            if let Sequence(parts) | All(parts) = &a.term {
                let (min, max) = a.range();
                return min >= b.min
                    && fits(max, b.max)
                    && parts
                        .iter()
                        .all(|x| bs.iter().any(|y| self.restricts(x, y)));
            }
            return bs.iter().any(|part| {
                let mut branch = part.clone();
                branch.min = branch.min.saturating_mul(b.min);
                branch.max = product(branch.max, b.max);
                self.restricts(a, &branch)
            });
        }
        if let Sequence(bs) | All(bs) = &b.term
            && matches!(a.term, Element(_) | Any(_))
        {
            return bs.iter().enumerate().any(|(i, y)| {
                self.restricts(a, y) && bs.iter().enumerate().all(|(j, p)| j == i || p.nullable())
            }) && b.min <= 1
                && b.max != Some(0);
        }
        if a.min < b.min || !fits(a.max, b.max) {
            return false;
        }
        match (&a.term, &b.term) {
            (Element(x), Element(y)) => {
                self.compatible(x, y) || (y.reference && self.substitutes(&x.name, &y.name))
            }
            (Choice(xs), Choice(ys)) => xs.iter().all(|x| ys.iter().any(|y| self.restricts(x, y))),
            (Sequence(xs), Sequence(ys)) => {
                let mut remaining = ys.iter();
                for x in xs {
                    loop {
                        let Some(y) = remaining.next() else {
                            return false;
                        };
                        if self.restricts(x, y) {
                            break;
                        }
                        if !y.nullable() {
                            return false;
                        }
                    }
                }
                remaining.all(Particle::nullable)
            }
            (All(xs) | Sequence(xs), All(ys)) => {
                let mut used = HashSet::new();
                for x in xs {
                    let Some((i, _)) = ys
                        .iter()
                        .enumerate()
                        .find(|(i, y)| !used.contains(i) && self.restricts(x, y))
                    else {
                        return false;
                    };
                    used.insert(i);
                }
                ys.iter()
                    .enumerate()
                    .all(|(i, y)| used.contains(&i) || y.nullable())
            }
            _ => false,
        }
    }
}
fn fits(a: Option<usize>, b: Option<usize>) -> bool {
    b.is_none_or(|limit| a.is_some_and(|n| n <= limit))
}
fn product(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    if a == Some(0) || b == Some(0) {
        Some(0)
    } else {
        a?.checked_mul(b?)
    }
}
impl Particle {
    fn simplify(&self) -> &Self {
        match &self.term {
            Term::Sequence(v) | Term::All(v) | Term::Choice(v)
                if self.min == 1 && self.max == Some(1) && v.len() == 1 =>
            {
                v[0].simplify()
            }
            _ => self,
        }
    }
    fn nullable(&self) -> bool {
        self.max == Some(0)
            || self.min == 0
            || match &self.term {
                Term::Sequence(v) | Term::All(v) => v.iter().all(Self::nullable),
                Term::Choice(v) => v.iter().any(Self::nullable),
                _ => false,
            }
    }
    fn range(&self) -> (usize, Option<usize>) {
        let (min, max) = match &self.term {
            Term::Sequence(v) | Term::All(v) => v
                .iter()
                .map(Self::range)
                .fold((0usize, Some(0usize)), |(a, b), (x, y)| {
                    (a.saturating_add(x), b.and_then(|n| n.checked_add(y?)))
                }),
            Term::Choice(v) => v
                .iter()
                .map(Self::range)
                .reduce(|(a, b), (x, y)| (a.min(x), b.zip(y).map(|(i, j)| i.max(j))))
                .unwrap_or((0, Some(0))),
            _ => (1, Some(1)),
        };
        (min.saturating_mul(self.min), product(max, self.max))
    }
    fn within(&self, w: &Wildcard) -> bool {
        match &self.term {
            Term::Any(x) => x.subset(w),
            Term::Element(d) => w.accepts(&d.name.uri),
            Term::Sequence(v) | Term::Choice(v) | Term::All(v) => v.iter().all(|p| p.within(w)),
        }
    }
}
impl Wildcard {
    pub(super) fn subset(&self, base: &Self) -> bool {
        use NamespaceConstraint::{Any, OneOf, Other};
        !matches!(
            (self.process, base.process),
            (Process::Skip, Process::Lax | Process::Strict) | (Process::Lax, Process::Strict)
        ) && match (&self.namespaces, &base.namespaces) {
            (_, Any) => true,
            (Other(a), Other(b)) => a == b || b.is_empty(),
            (OneOf(list), _) => list.iter().all(|uri| base.accepts(uri)),
            _ => false,
        }
    }
}

impl SchemaRegistry {
    fn check_facets(&self, t: &TypeDefinition, parent: TypeId) -> Result<()> {
        if t.facets.is_empty() {
            return Ok(());
        }
        let invalid = |msg: &str| Invalid(format!("{msg} for {:?}", t.name));
        // Facets follow the effective simple value. The complex base chain
        // independently determines inherited attributes and particle restrictions.
        let value_chain = || std::iter::successors(Some(parent), |id| {
            let d = &self.types[id.0];
            d.inline_value.or(d.base)
        });
        let Some(root) = value_chain().map(|id| &self.types[id.0]).find(|d| {
            d.list_item.is_some()
                || !d.union_members.is_empty()
                || d.name.as_ref().is_some_and(|q| q.uri == XSD)
        }) else {
            return Ok(());
        };
        let local = root.name.as_ref().map_or("", |q| q.local.as_str());
        let has_base = |local| value_chain().any(|id| id == self.names[&name(XSD, local)]);
        let decimal = has_base("decimal");
        let integer = has_base("integer");
        let length_allowed = root.list_item.is_some()
            || has_base("string")
            || matches!(
                local,
                "hexBinary" | "base64Binary" | "anyURI" | "QName" | "NOTATION"
            );
        let ordered = decimal
            || matches!(
                local,
                "float"
                    | "double"
                    | "date"
                    | "dateTime"
                    | "dateTimeStamp"
                    | "time"
                    | "gDay"
                    | "gMonth"
                    | "gMonthDay"
                    | "gYear"
                    | "gYearMonth"
                    | "duration"
                    | "yearMonthDuration"
                    | "dayTimeDuration"
            );
        let mut seen = HashSet::new();
        let mut lo = 0;
        let mut hi = usize::MAX;
        let mut total = usize::MAX;
        let mut fraction = None;
        let mut whitespace = match local {
            "string" => 0,
            "normalizedString" => 1,
            _ => 2,
        };
        let mut lower: Option<(Atomic, bool)> = None;
        let mut upper = None;
        for (k, _) in &t.facets {
            if !matches!(k.as_str(), "pattern" | "enumeration") && !seen.insert(k.as_str()) {
                return Err(invalid("duplicate facet"));
            }
        }
        if (seen.contains("minInclusive") && seen.contains("minExclusive"))
            || (seen.contains("maxInclusive") && seen.contains("maxExclusive"))
            || (seen.contains("length")
                && (seen.contains("minLength") || seen.contains("maxLength")))
        {
            return Err(invalid("conflicting facets"));
        }
        let mut fixed = HashMap::new();
        for d in value_chain()
            .map(|id| &self.types[id.0])
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .chain([t])
        {
            for ((key, v), ns) in d.facets.iter().zip(&d.facet_namespaces) {
                let k = key.as_str();
                if fixed.get(k).is_some_and(|s: &&String| *s != v) {
                    return Err(invalid("changed fixed facet"));
                }
                if d.fixed_facets.contains(k) {
                    fixed.insert(k, v);
                }
                let number = || {
                    v.parse::<usize>()
                        .map_err(|_| invalid("invalid numeric facet"))
                };
                match k {
                    "pattern" => (),
                    "enumeration" => {
                        if std::ptr::eq(t, d) {
                            self.value(parent, v, ns)
                                .map_err(|_| invalid("enumeration outside base value space"))?;
                        }
                    }
                    "whiteSpace" => {
                        let rank = match v.as_str() {
                            "preserve" => 0,
                            "replace" => 1,
                            _ => 2,
                        };
                        if rank < whitespace || !root.union_members.is_empty() {
                            return Err(invalid("invalid whitespace restriction"));
                        }
                        whitespace = rank;
                    }
                    "length" | "minLength" | "maxLength" => {
                        let n = number()?;
                        if !length_allowed || n < lo || n > hi {
                            return Err(invalid("invalid length restriction"));
                        }
                        if k != "maxLength" {
                            lo = n;
                        }
                        if k != "minLength" {
                            hi = n;
                        }
                    }
                    "totalDigits" | "fractionDigits" => {
                        let n = number()?;
                        if !decimal {
                            return Err(invalid("digit facet on non-decimal"));
                        }
                        if k == "totalDigits" {
                            if n > total {
                                return Err(invalid("weakened totalDigits"));
                            }
                            total = n;
                        } else {
                            if integer && n != 0 || fraction.is_some_and(|old| n > old) {
                                return Err(invalid("invalid fractionDigits"));
                            }
                            fraction = Some(n);
                        }
                    }
                    _ => {
                        if !ordered {
                            return Err(invalid("ordering facet on unordered type"));
                        }
                        let rhs = self
                            .value(self.names[&name(XSD, local)], v, ns)
                            .map_err(|_| invalid("invalid facet bound"))?
                            .items
                            .remove(0);
                        let min = k.starts_with("min");
                        let exclusive = k.ends_with("Exclusive");
                        let bound = if min { &mut lower } else { &mut upper };
                        if let Some((prev, open)) = bound
                            && !(schema_compare(if min { "gt" } else { "lt" }, &rhs, prev)
                                || schema_compare("eq", &rhs, prev) && (!*open || exclusive))
                        {
                            return Err(invalid("weakened bound"));
                        }
                        *bound = Some((rhs, exclusive));
                    }
                }
            }
        }
        if fraction.is_some_and(|n| n > total) {
            return Err(invalid("fractionDigits exceeds totalDigits"));
        }
        if let (Some((a, x)), Some((b, y))) = (lower, upper)
            && !schema_compare(if x || y { "lt" } else { "le" }, &a, &b)
        {
            return Err(invalid("inconsistent bounds"));
        }
        Ok(())
    }
}

// At every decision point a child name must identify one particle, including
// choices exposed by skipping optional groups and repeating a group.
impl Particle {
    fn first<'p>(&'p self, out: &mut Vec<&'p Term>) {
        if self.max == Some(0) {
            return;
        }
        match &self.term {
            Term::Element(_) | Term::Any(_) => out.push(&self.term),
            Term::Choice(parts) | Term::All(parts) => {
                for p in parts {
                    p.first(out)
                }
            }
            Term::Sequence(parts) => {
                for p in parts {
                    p.first(out);
                    if !p.nullable() {
                        break;
                    }
                }
            }
        }
    }
}
impl SchemaRegistry {
    fn overlaps(&self, left: &Term, right: &Term) -> bool {
        let matches = |d: &Declaration, q: &QName| {
            d.name == *q || (d.reference && self.substitutes(q, &d.name))
        };
        match (left, right) {
            (Term::Element(a), Term::Element(b)) => matches(a, &b.name) || matches(b, &a.name),
            (Term::Any(a), Term::Any(b)) => match (&a.namespaces, &b.namespaces) {
                (NamespaceConstraint::OneOf(list), _) => list.iter().any(|u| b.accepts(u)),
                (_, NamespaceConstraint::OneOf(list)) => list.iter().any(|u| a.accepts(u)),
                _ => true,
            },
            (Term::Element(d), Term::Any(w)) | (Term::Any(w), Term::Element(d)) => {
                w.accepts(&d.name.uri)
                    || (d.reference
                        && self
                            .substitutions
                            .keys()
                            .any(|q| w.accepts(&q.uri) && matches(d, q)))
            }
            _ => false,
        }
    }
    fn disjoint(&self, left: &[&Term], right: &[&Term]) -> Result<()> {
        if left.iter().any(|a| {
            right
                .iter()
                .any(|b| !std::ptr::eq(*a, *b) && self.overlaps(a, b))
        }) {
            return Err(Invalid(
                "ambiguous content model: multiple particles match the same child".into(),
            ));
        }
        Ok(())
    }
    fn check_sequence<'a>(
        &self,
        parts: impl Iterator<Item = &'a Particle>,
        mut follow: Vec<&'a Term>,
    ) -> Result<()> {
        for p in parts {
            self.check_particle(p, &follow)?;
            if !p.nullable() {
                follow.clear();
            }
            p.first(&mut follow);
        }
        Ok(())
    }
    fn check_particle<'a>(&self, p: &'a Particle, follow: &[&'a Term]) -> Result<()> {
        if p.max == Some(0) {
            return Ok(());
        }
        let mut first = vec![];
        p.first(&mut first);
        if p.max != Some(p.min) || p.nullable() {
            self.disjoint(&first, follow)?;
        }
        let mut next = follow.to_vec();
        if p.max.is_none_or(|m| m > 1) {
            next.extend(first);
        }
        match &p.term {
            Term::Sequence(parts) => self.check_sequence(parts.iter().rev(), next)?,
            Term::Choice(parts) | Term::All(parts) => {
                let mut prior = vec![];
                for sub in parts {
                    let mut branch = vec![];
                    sub.first(&mut branch);
                    self.disjoint(&prior, &branch)?;
                    prior.extend(branch);
                    self.check_particle(sub, &next)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
}
