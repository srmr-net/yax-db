//! Per-invocation output destinations. Reserve a URI before evaluating its
//! constructor so recursive writes cannot replace an unfinished document.
use super::*;
use iri_string::types::IriAbsoluteStr;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
};

type Secondary<'a> = BTreeMap<String, ResultDocument<'a>>;
pub(super) type Delivery<'a> = (Output<'a>, Definition, Secondary<'a>);
pub(super) struct Destinations<'a> {
    pub base: String,
    tree: Option<bool>,
    reserved: RefCell<HashSet<String>>,
    principal: RefCell<Option<(Output<'a>, Definition)>>,
    secondary: RefCell<Secondary<'a>>,
}
impl<'a> Destinations<'a> {
    pub fn new(base: Option<&str>, tree: Option<bool>) -> Result<Self> {
        let base = base.unwrap_or("memory:/principal.xml");
        let base = IriAbsoluteStr::new(base)
            .map_err(|_| error("XTDE1490", base))?
            .normalize()
            .to_string();
        Ok(Self {
            base,
            tree,
            reserved: Default::default(),
            principal: Default::default(),
            secondary: Default::default(),
        })
    }
    pub(super) fn checkpoint(&self) -> HashSet<String> {
        self.reserved.borrow().clone()
    }
    pub(super) fn rollback(&self, before: HashSet<String>) {
        // Completed secondary documents remain available. Release reservations
        // made in the failed attempt so the handler can replace them.
        if !before.contains(&self.base) {
            self.principal.take();
        }
        self.reserved.replace(before);
    }
    pub(super) fn finish_handler(&self) {
        self.reserved
            .borrow_mut()
            .extend(self.secondary.borrow().keys().cloned());
    }
    fn reserve(&self, href: &str) -> Result<String> {
        let absolute = crate::query::resolve_uri(href, Some(&self.base))
            .map_err(|_| error("XTDE1490", href))?;
        let uri = IriAbsoluteStr::new(&absolute)
            .map_err(|_| error("XTDE1490", href))?
            .normalize()
            .to_string();
        if !self.reserved.borrow_mut().insert(uri.clone()) {
            return Err(error("XTDE1490", uri));
        }
        Ok(uri)
    }
    pub fn finish(&self, implicit: Output<'a>, def: &Definition) -> Result<Delivery<'a>> {
        let (output, definition) = if let Some(explicit) = self.principal.take() {
            if !implicit.is_empty_result()? {
                return Err(error("XTDE1490", &self.base));
            }
            explicit
        } else {
            (implicit, def.clone())
        };
        Ok((output, definition, self.secondary.take()))
    }
}

impl Redirect {
    pub(in crate::xslt) fn context(&self) -> StaticContext {
        let mut sc = StaticContext::default();
        for (p, u) in self.namespaces.iter().rev() {
            if !p.is_empty() {
                sc.namespace(p, u);
            }
        }
        sc
    }
    fn definition<'a>(&self, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<Definition> {
        let sc = self.context();
        let name = self
            .format
            .as_ref()
            .map(|parts| {
                let text = expand(parts, f, g)?;
                sc.variable_name(&text).map_err(|_| error("XTDE1460", text))
            })
            .transpose()?;
        let mut def = g.exe.definition(name.as_ref())?.clone();
        let default_ns = self
            .namespaces
            .iter()
            .find(|(p, _)| p.is_empty())
            .map_or("", |(_, u)| u.as_str());
        for (key, parts) in &self.properties {
            let raw = expand(parts, f, g)?;
            if let Some(value) = serialization::property(&mut def, key, &raw, &sc, default_ns)
                .map_err(|e| match e.code.as_str() {
                    "XTSE0020" | "XTSE1570" | "XTSE0280" => error("XTDE0030", e.message),
                    _ => e,
                })?
            {
                def.params.values.insert(key.clone(), value);
            }
        }
        for q in &self.maps {
            let map = g
                .exe
                .program
                .outputs
                .resolved
                .get(q)
                .ok_or_else(|| error("XTSE1590", &q.local))?;
            def.params.replacements.extend(map.clone());
        }
        if let Some((base, parts)) = &self.parameter_document {
            let href = expand(parts, f, g)?;
            let uri = crate::query::resolve_uri(&href, Some(base))
                .map_err(|_| error("SEPM0016", &href))?;
            let xml =
                (g.parameters)(compiler::resource(&uri)).ok_or_else(|| error("SEPM0016", &uri))?;
            let params = crate::query::Serialization::from_document(&xml)
                .map_err(|(code, msg)| error(code.to_string(), msg))?;
            def.params.values.extend(params.values);
            def.params.cdata.extend(params.cdata);
            def.params.suppress.extend(params.suppress);
            def.params.replacements.extend(params.replacements);
        }
        def.clear_empty_doctype();
        Ok(def)
    }
}
impl Executable {
    pub(super) fn redirect<'a>(
        &self,
        r: &Redirect,
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<()> {
        let dest = g
            .destinations
            .as_ref()
            .ok_or_else(|| error("XTDE1480", "result-document in temporary output state"))?;
        let href = r
            .href
            .as_ref()
            .map(|p| expand(p, &f, g))
            .transpose()?
            .unwrap_or_default();
        let uri = dest.reserve(&href)?;
        let def = r.definition(&f, g)?;
        let mut local = g.clone();
        local.output_uri = (uri != dest.base || g.output_uri.is_some()).then(|| uri.clone());
        f.depth += 1;
        if f.depth > 4096 {
            return Err(unsupported("template depth limit"));
        }
        let tree = if uri == dest.base { dest.tree } else { None };
        let mut out = stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
            self.render_result(Frame::Body(&r.body, f), &local, &def, tree)
        })?;
        if !matches!(r.validation, Validation::Preserve | Validation::Strip) {
            let items = self.validate(r.validation, out.value()?)?;
            out = Output::new(!tree.unwrap_or_else(|| def.build_tree()));
            out.sequence(items)?;
        }
        if uri == dest.base {
            dest.principal.replace(Some((out, def)));
        } else {
            dest.secondary.borrow_mut().insert(
                uri.clone(),
                ResultDocument {
                    items: out.value_at(Some(&uri))?,
                    definition: def,
                },
            );
        }
        Ok(())
    }
}
