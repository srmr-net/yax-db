use super::*;

impl Element<'_> {
    pub(super) fn dynamic_xpath(self, depth: usize, sc: &StaticContext) -> Result<Instruction> {
        self.check(&[
            "xpath",
            "context-item",
            "namespace-context",
            "schema-aware",
            "base-uri",
            "with-params",
            "as",
            "use-when",
        ])?;
        let attr = |name| self.attr(name).map(|s| xpath(sc, s)).transpose();
        let source = xpath(sc, self.require("xpath")?)?;
        if self
            .attr("schema-aware")
            .is_some_and(|v| !v.contains(['{', '}']))
        {
            self.flag("schema-aware")?;
        }
        let mut scope = self.scope();
        scope.retain(|(p, _)| !p.is_empty());
        scope.push((
            "".into(),
            self.option("xpath-default-namespace").unwrap_or("").into(),
        ));
        let mut arguments = vec![];
        let mut names = std::collections::HashSet::new();
        let mut fallback = None;
        for pre in self.content() {
            let e = Self { pre, ..self };
            match self.doc.name(pre).filter(|n| n.uri == XSL).map(|n| n.local) {
                Some("with-param") => {
                    if e.attr("tunnel").is_some() {
                        return Err(error("XTSE0090", "tunnel on xsl:evaluate parameter"));
                    }
                    let b = e.binding(false, depth)?;
                    if !names.insert(b.name.clone()) {
                        return Err(error("XTSE0670", b.name.local));
                    }
                    arguments.push(b);
                }
                Some("fallback") => fallback
                    .get_or_insert_with(Vec::new)
                    .extend(e.body(depth + 1)?),
                _ => return Err(error("XTSE0010", "unexpected child of xsl:evaluate")),
            }
        }
        Ok(Instruction::Evaluate(Box::new(DynamicXPath {
            xpath: source,
            context: attr("context-item")?,
            namespaces: attr("namespace-context")?,
            params: attr("with-params")?,
            module_uri: self.location("")?,
            arguments,
            base: self.attr("base-uri").map(|s| avt(sc, s)).transpose()?,
            schema: avt(sc, self.attr("schema-aware").unwrap_or("no"))?,
            result: self
                .attr("as")
                .map(|s| BindingType::compile(sc, s).map_err(|e| query_error(e, Some(s))))
                .transpose()?,
            fallback,
            scope,
            collation: sc.collation.clone(),
            cache: Default::default(),
        })))
    }
}
