//! Static stylesheet processing in inclusion order. Keep original PREs and
//! source locations while exposing only effective attributes and children.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Filter {
    pub base: String,
    pub scope: Option<std::sync::Arc<PackageScope>>,
    pub originals: Vec<(std::ops::Range<usize>, std::sync::Arc<PackageScope>)>,
    pub extensions: HashSet<String>,
    pub removed: HashSet<usize>,
    pub shadows: HashMap<usize, String>,
    pub constants: HashMap<usize, Vec<Atomic>>,
}

pub(super) struct StaticBinding {
    precedence: Vec<usize>,
    param: bool,
    atoms: Vec<Atomic>,
}

impl Element<'_> {
    pub(super) fn static_context(self) -> Result<StaticContext> {
        let mut sc = StaticContext::default();
        sc.xslt_static = true;
        sc.xslt_location = self.locations.get(&self.pre).cloned();
        for (prefix, uri) in self.scope() {
            if !prefix.is_empty() {
                sc.namespace(&prefix, &uri);
            }
        }
        sc.namespace("", self.option("xpath-default-namespace").unwrap_or(""));
        sc.set_base_uri(&self.resolve_from(&self.filter.base, "")?)
            .map_err(|_| error("XTSE0165", self.uri))?;
        Ok(sc)
    }
    fn shadow(self, raw: &str) -> Result<String> {
        let mut value = String::new();
        let ctx = self.declarations.statics.borrow();
        for part in avt(&self.static_context()?, raw)? {
            match part {
                Segment::Text(s) => value.push_str(&s),
                Segment::Expression(q) => {
                    value.push_str(&execute::string(evaluate(&q, &ctx)?, " ")?)
                }
            }
        }
        Ok(value)
    }
}
impl modules::Module {
    pub(super) fn include_element(
        &mut self,
        pre: usize,
        env: &Declarations,
        root: bool,
    ) -> Result<bool> {
        let e = self.element(pre, env);
        let instruction = e.name().uri == XSL;
        let uri = if instruction { "" } else { XSL };
        let mut shadows = vec![];
        let mut condition = None;
        for i in e.doc.table().attributes(pre).unwrap() {
            let n = e.doc.name(i).unwrap();
            if n.uri != uri {
                continue;
            }
            if n.local == "use-when" {
                condition = Some(i);
            }
            if instruction && n.local.starts_with('_') && !n.local.starts_with("__") {
                shadows.push(i);
            }
        }
        // Decide inclusion before touching unrelated shadow expressions.
        let test = shadows
            .iter()
            .copied()
            .find(|&i| e.doc.name(i).unwrap().local == "_use-when");
        let mut included = true;
        if let Some(i) = test.or(condition) {
            let raw = e.doc.value(i).unwrap();
            let source = if test.is_some() {
                e.shadow(raw)?
            } else {
                raw.into()
            };
            let q = xpath(&e.static_context()?, &source)?;
            let values = evaluate(&q, &env.statics.borrow())?;
            if !crate::query::effective_boolean(&values).ok_or_else(|| error("FORG0006", source))? {
                // On the module root only its children are excluded.
                if !root {
                    self.filter.removed.insert(pre);
                    return Ok(false);
                }
                included = false;
            }
        }
        if instruction
            && e.attrs()
                .any(|(n, _)| n.uri == XSL && n.local == "use-when")
        {
            return Err(error("XTSE0090", "qualified use-when on an XSLT element"));
        }
        self.filter.removed.extend(condition);
        self.filter.removed.extend(test);
        for i in shadows.into_iter().filter(|i| Some(*i) != test) {
            let e = self.element(pre, env);
            let target = &e.doc.name(i).unwrap().local[1..];
            let original = e.doc.table().attributes(pre).unwrap().find(|&a| {
                e.doc
                    .name(a)
                    .is_some_and(|n| n.uri.is_empty() && n.local == target)
            });
            let value = e.shadow(e.doc.value(i).unwrap())?;
            self.filter.removed.extend(original);
            self.filter.shadows.insert(i, value);
        }
        Ok(included)
    }

    pub(super) fn preprocess(
        &mut self,
        pre: usize,
        env: &Declarations,
        parameters: &HashMap<QName, Vec<Atomic>>,
        precedence: &[usize],
    ) -> Result<bool> {
        let mut stack = vec![pre];
        while let Some(p) = stack.pop() {
            let e = self.element(p, env);
            if !matches!(e.doc.table().records()[p].kind(), NodeKind::Element(_)) {
                continue;
            }
            if !self.include_element(p, env, false)? {
                if p == pre {
                    return Ok(false);
                }
                continue;
            }
            let e = self.element(p, env);
            stack.extend(children(e.doc, p));
        }
        let e = self.element(pre, env);
        if e.name().uri == XSL
            && matches!(e.name().local, "variable" | "param")
            && e.flag("static")?
        {
            let mut binding = e.binding(true, 0)?;
            let param = binding.param;
            let supplied = parameters.get(&binding.name).cloned();
            let mut rank = precedence.to_vec();
            // A parent outranks its imports, and later sibling imports win.
            rank.push(usize::MAX);
            let mut bindings = env.bindings.borrow_mut();
            if let Some(old) = bindings.get(&binding.name)
                && old.precedence > rank
            {
                self.filter.constants.insert(pre, old.atoms.clone());
                return Ok(true);
            }
            binding.freeze(&mut env.statics.borrow_mut(), supplied)?;
            let Initializer::Constant(value) = binding.init else {
                unreachable!()
            };
            if let Some(old) = bindings.get(&binding.name)
                && old.precedence < rank
                && (old.param != param
                    || (!(param && parameters.contains_key(&binding.name)) && old.atoms != value))
            {
                return Err(error("XTSE3450", binding.name.local));
            }
            bindings.insert(
                binding.name,
                StaticBinding {
                    precedence: rank,
                    param,
                    atoms: value.clone(),
                },
            );
            self.filter.constants.insert(pre, value);
        }
        Ok(true)
    }
}
