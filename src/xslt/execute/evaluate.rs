use super::*;

fn map_entries<'a, 'b>(items: &'b [Item<'a>]) -> Result<&'b [(Atomic, Sequence<'a>)]> {
    if let [Item::Function(m)] = items
        && let Some(entries) = m.as_map()
    {
        return Ok(entries);
    }
    Err(error("XTTE3165", "expected a single map"))
}

impl Executable {
    fn compile_dynamic(&self, d: &DynamicXPath, key: XPathKey) -> Result<Query> {
        // Retain one static context per instruction. Never cache the focus or variable values.
        if let Some((previous, query)) = &*d.cache.lock().unwrap()
            && previous == &key
        {
            return Ok(query.clone());
        }
        let mut sc = StaticContext::default();
        for (prefix, uri) in &key.namespaces {
            sc.namespace(prefix, uri);
        }
        if key.schema {
            sc.schemas = self.program.schemas.clone();
        }
        sc.xslt_location = d.xpath.xslt_location.clone();
        sc.collation = d.collation.clone();
        sc.formats = d.xpath.formats.clone();
        if let Some(base) = &key.base {
            sc.set_base_uri(base)
                .map_err(|c| error(c.to_string(), base))?;
        }
        sc.stylesheet_functions = Arc::new(
            self.program
                .functions
                .iter()
                .filter(|(_, v)| v.public)
                .map(|(k, _)| k.clone())
                .collect(),
        );
        let q = sc.compile(Language::XPath, &key.source).map_err(|e| {
            if e.code == crate::query::ErrorCode::Unsupported {
                unsupported(e.message)
            } else {
                error("XTDE3160", e.to_string())
            }
        })?;
        if key.source.len() <= 65536 {
            *d.cache.lock().unwrap() = Some((key, q.clone()));
        }
        Ok(q)
    }

    pub(super) fn dynamic_xpath<'a>(
        &self,
        d: &DynamicXPath,
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<Sequence<'a>> {
        let input = f.evaluate(&d.xpath, g)?;
        if input.is_empty() {
            return Err(error("XPTY0004", "xpath requires a string"));
        }
        let source =
            crate::query::optional_string(&input).map_err(|(c, m)| error(c.to_string(), m))?;
        let schema = match expand(&d.schema, f, g)?.trim() {
            "yes" | "true" | "1" => true,
            "no" | "false" | "0" => false,
            v => return Err(error("XTDE0030", v)),
        };
        let mut base = Some(d.module_uri.clone());
        if let Some(parts) = &d.base {
            let raw = expand(parts, f, g)?;
            if !raw.is_empty() {
                base = Some(
                    crate::query::resolve_uri(&raw, base.as_deref())
                        .map_err(|(c, m)| error(c.to_string(), m))?,
                );
            }
        }
        let namespaces = if let Some(q) = &d.namespaces {
            let v = f.evaluate(q, g)?;
            let [Item::Node(n)] = v.as_slice() else {
                return Err(error("XTTE3170", "namespace-context requires one node"));
            };
            let mut seen = std::collections::HashSet::new();
            n.document()
                .namespace_scope(n.pre())
                .filter(|(p, _)| seen.insert(*p))
                .map(|(p, u)| (p.into(), u.into()))
                .collect()
        } else {
            d.scope.clone()
        };
        let q = self.compile_dynamic(
            d,
            XPathKey {
                source,
                namespaces,
                base,
                schema,
            },
        )?;
        let mut ctx = DynamicContext::default();
        ctx.use_indexes(!g.scan);
        g.environment(&mut ctx, true);
        if let Some(c) = &d.context {
            let v = f.evaluate(c, g)?;
            match v.as_slice() {
                [] => (),
                [item] => ctx.set_focus(item.clone(), 1, 1).unwrap(),
                _ => return Err(error("XTTE3210", "context-item requires at most one item")),
            }
        }
        let mut values = Values::new();
        if let Some(p) = &d.params {
            for (k, v) in map_entries(&f.evaluate(p, g)?)? {
                let Atomic::QName(n) = k.primitive() else {
                    return Err(error("XTTE3165", "with-params keys must be QNames"));
                };
                values.insert(n.clone(), v.clone());
            }
        }
        for b in &d.arguments {
            if !values.contains_key(&b.name) {
                let value = self.binding_value(b, f, g, None).map_err(|mut e| {
                    if e.code == "XTTE0570" {
                        e.code = "XTTE0590".into();
                    }
                    e
                })?;
                values.insert(b.name.clone(), value);
            }
        }
        for name in q.external_names() {
            if !values.contains_key(name) {
                return Err(error(
                    "XPST0008",
                    format!("unbound variable ${}", name.local),
                ));
            }
        }
        for (name, value) in values {
            ctx.bind(name, value);
        }
        let result = evaluate(&q, &ctx)?;
        match &d.result {
            Some(ty) => ty
                .convert(result)
                .map_err(|_| error("XPTY0004", "xsl:evaluate result does not match as")),
            None => Ok(result),
        }
    }
}
