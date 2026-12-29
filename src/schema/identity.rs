//! XML Schema identity constraints. Compile the restricted XPath grammar at
//! schema load time and evaluate it against the completed, typed instance.
use super::{Document, HashMap, NodeKind, QName, SchemaError, Validated, ValidationError, compile::Element, name, validate::error};
use crate::atomic::{Atomic, schema_compare};
use SchemaError::Invalid;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub(super) struct Constraint {
    required: bool,
    refer: Option<QName>,
    selector: Path,
    fields: Vec<Path>,
}
#[derive(Clone, Debug)]
struct Path(Vec<Branch>);
#[derive(Clone, Debug)]
struct Branch {
    descendants: bool,
    steps: Vec<Step>,
    attribute: Option<Step>,
}
#[derive(Clone, Debug)]
struct Step {
    uri: Option<String>,
    local: Option<String>,
}
impl Step {
    fn parse(e: Element, s: &str) -> Result<Self, SchemaError> {
        let q = if s == "*" {
            return Ok(Self {
                uri: None,
                local: None,
            });
        } else if let Some(prefix) = s.strip_suffix(":*") {
            return Ok(Self {
                uri: Some(e.qname(&format!("{prefix}:x"))?.uri),
                local: None,
            });
        } else if s.contains(':') {
            e.qname(s)?
        } else if crate::import::ncname(s) {
            name("", s)
        } else {
            return Err(Invalid(format!("invalid identity step {s}")));
        };
        Ok(Self {
            uri: Some(q.uri),
            local: Some(q.local),
        })
    }
    fn matches(&self, uri: &str, local: &str) -> bool {
        self.uri.as_deref().is_none_or(|u| u == uri)
            && self.local.as_deref().is_none_or(|n| n == local)
    }
}
impl Path {
    fn parse(e: Element, field: bool) -> Result<Self, SchemaError> {
        let mut branches = vec![];
        for path in e.required("xpath")?.split('|') {
            let path = path.trim();
            let mut branch = Branch {
                descendants: path.starts_with(".//"),
                steps: vec![],
                attribute: None,
            };
            let mut steps = path
                .strip_prefix(".//")
                .unwrap_or(path)
                .split('/')
                .peekable();
            while let Some(raw) = steps.next() {
                let s = raw.trim();
                if s == "." {
                    continue;
                }
                if let Some(attr) = s
                    .strip_prefix('@')
                    .or_else(|| s.strip_prefix("attribute::"))
                {
                    if !field || steps.peek().is_some() {
                        return Err(Invalid(
                            "attribute outside final identity field step".into(),
                        ));
                    }
                    branch.attribute = Some(Step::parse(e, attr.trim())?);
                } else {
                    branch.steps.push(Step::parse(
                        e,
                        s.strip_prefix("child::").unwrap_or(s).trim(),
                    )?);
                }
            }
            branches.push(branch);
        }
        Ok(Self(branches))
    }

    fn select(
        &self,
        d: &Document,
        root: usize,
        defaults: &DefaultsMap,
    ) -> BTreeSet<(usize, Option<usize>)> {
        let t = d.table();
        let mut result = BTreeSet::new();
        for b in &self.0 {
            let mut current = vec![root];
            if b.descendants {
                current.extend(
                    t.descendants(root)
                        .into_iter()
                        .flatten()
                        .filter(|&i| matches!(t.records()[i].kind(), NodeKind::Element(_))),
                );
            }
            for step in &b.steps {
                let mut next = vec![];
                for p in current {
                    for i in std::iter::successors(t.first_child(p), |&i| t.next_sibling(i)) {
                        if matches!(t.records()[i].kind(), NodeKind::Element(_))
                            && d.name(i).is_some_and(|n| step.matches(n.uri, n.local))
                        {
                            next.push(i);
                        }
                    }
                }
                current = next;
            }
            for p in current {
                if let Some(step) = &b.attribute {
                    for i in t.attributes(p).into_iter().flatten() {
                        if d.name(i).is_some_and(|n| step.matches(n.uri, n.local)) {
                            result.insert((i, None));
                        }
                    }
                    if let Some(extra) = defaults.get(&p) {
                        for (i, (n, _)) in extra.iter().enumerate() {
                            if step.matches(&n.uri, &n.local) {
                                result.insert((p, Some(i)));
                            }
                        }
                    }
                } else {
                    result.insert((p, None));
                }
            }
        }
        result
    }
}
impl Constraint {
    pub(super) fn compile(e: Element) -> Result<Self, SchemaError> {
        let mut parts = e.children();
        let Some(sel) = parts.next() else {
            return Err(Invalid("missing selector".into()));
        };
        if sel.kind()? != "selector" {
            return Err(Invalid("expected selector".into()));
        }
        let mut fields = vec![];
        for part in parts {
            if part.kind()? != "field" {
                return Err(Invalid("expected field".into()));
            }
            fields.push(Path::parse(part, true)?);
        }
        if fields.is_empty() {
            return Err(Invalid("missing identity field".into()));
        }
        let refer = if e.kind()? == "keyref" {
            Some(e.qname(e.required("refer")?)?)
        } else {
            None
        };
        Ok(Self {
            required: e.kind()? == "key",
            refer,
            selector: Path::parse(sel, false)?,
            fields,
        })
    }
}
pub(super) fn check_references(all: &HashMap<QName, Constraint>) -> Result<(), SchemaError> {
    for c in all.values() {
        if let Some(q) = &c.refer
            && !all
                .get(q)
                .is_some_and(|r| r.refer.is_none() && r.fields.len() == c.fields.len())
        {
            return Err(Invalid(format!(
                "invalid keyref target or field count {q:?}"
            )));
        }
    }
    Ok(())
}

type DefaultsMap = HashMap<usize, Vec<(QName, Vec<Atomic>)>>;
type Tuple = Vec<Vec<Atomic>>;
// Bucket common string, numeric and QName keys. Always compare the full
// typed tuple, including values such as dates with equivalent time zones.
const ZERO_F32: f32 = 0.0;
fn bucket(row: &Tuple) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    for field in row {
        field.len().hash(&mut hash);
        for atom in field {
            match atom.primitive() {
                Atomic::String(v) | Atomic::UntypedAtomic(v) => v.hash(&mut hash),
                Atomic::QName(q) => q.hash(&mut hash),
                Atomic::Boolean(v) => v.hash(&mut hash),
                Atomic::Integer(_)
                | Atomic::BigInteger(_)
                | Atomic::Decimal(_)
                | Atomic::Double(_) => {
                    if let Ok(v) = atom.string_value().parse::<f32>()
                        && v != ZERO_F32
                        && v.is_finite()
                    {
                        v.to_bits().hash(&mut hash);
                    }
                }
                _ => (),
            }
        }
    }
    hash.finish()
}
fn equal(a: &Tuple, b: &Tuple) -> bool {
    a.iter().zip(b).all(|(x,y)|{
        x.len()==y.len() && x.iter().zip(y).all(|(l,r)|{
            schema_compare("eq",l,r) || matches!((l.primitive(),r.primitive()),(Atomic::Double(a),Atomic::Double(b)) if a.is_nan()&&b.is_nan())
        })
    })
}
pub(super) fn validate(
    doc: &Document,
    types: &Validated,
    all: &HashMap<QName, Constraint>,
    scopes: &[(usize, &[QName])],
    defaults: &DefaultsMap,
) -> Result<(), ValidationError> {
    let mut tables: HashMap<(&QName, u64), Vec<(usize, Tuple)>> = HashMap::new();
    for &(scope, names) in scopes.iter().rev() {
        // Keys in the current scope and nested scopes precede reference resolution.
        for references in [false, true] {
            for name in names {
                let c = &all[name];
                if references != c.refer.is_some() {
                    continue;
                }
                'row: for (p, _) in c.selector.select(doc, scope, defaults) {
                    let mut row = vec![];
                    for field in &c.fields {
                        let selected = field.select(doc, p, defaults);
                        if selected.len() > 1 {
                            return Err(error(p, format!("multiple values for field of {name:?}")));
                        }
                        let value = match selected.first() {
                            Some(&(i, Some(j))) => Some(defaults[&i][j].1.clone()),
                            Some(&(i, None)) if !types.nil.contains(&i) => {
                                Some(types.values.get(&i).cloned().ok_or_else(|| {
                                    error(i, "identity field requires simple content")
                                })?)
                            }
                            _ => None,
                        };
                        let Some(value) = value else {
                            if c.required {
                                return Err(error(p, format!("missing key field {name:?}")));
                            }
                            continue 'row;
                        };
                        row.push(value);
                    }
                    let hash = bucket(&row);
                    if let Some(target) = &c.refer {
                        let end = scope + doc.table().records()[scope].subtree_size() as usize;
                        if !tables.get(&(target, hash)).is_some_and(|rows| {
                            rows.iter()
                                .any(|(s, key)| (scope..end).contains(s) && equal(key, &row))
                        }) {
                            return Err(error(p, format!("unresolved keyref {name:?}")));
                        }
                    } else {
                        let table = tables.entry((name, hash)).or_default();
                        if table
                            .iter()
                            .rev()
                            .take_while(|(s, _)| *s == scope)
                            .any(|(_, key)| equal(key, &row))
                        {
                            return Err(error(
                                p,
                                format!("duplicate key or unique value {name:?}"),
                            ));
                        }
                        table.push((scope, row));
                    }
                }
            }
        }
    }
    Ok(())
}
