use super::*;

impl Element<'_> {
    pub(super) fn merge(self, depth: usize) -> Result<Instruction> {
        self.check(&[])?;
        let mut sources: Vec<MergeSource> = vec![];
        let mut names = std::collections::HashSet::new();
        let mut action = None;
        for pre in self.content() {
            let e = Self { pre, ..self };
            match self.doc.name(pre).filter(|n| n.uri == XSL).map(|n| n.local) {
                Some("merge-source") if action.is_none() => {
                    let source = e.merge_source(depth)?;
                    if let Some(name) = &source.name
                        && !names.insert(name.clone())
                    {
                        return Err(error("XTSE3190", name));
                    }
                    if sources
                        .first()
                        .is_some_and(|s| s.keys.len() != source.keys.len())
                    {
                        return Err(error("XTSE2200", "inconsistent merge key counts"));
                    }
                    sources.push(source);
                }
                Some("merge-action") if !sources.is_empty() && action.is_none() => {
                    e.check(&[])?;
                    action = Some(e.body(depth + 1)?);
                }
                _ => {
                    return Err(error(
                        "XTSE0010",
                        "expected merge sources followed by a single action",
                    ));
                }
            }
        }
        let action = action.ok_or_else(|| error("XTSE0010", "missing xsl:merge-action"))?;
        Ok(Instruction::Merge(Box::new(Merge { sources, action })))
    }

    fn merge_source(self, depth: usize) -> Result<MergeSource> {
        self.check(&[
            "name",
            "select",
            "for-each-item",
            "for-each-source",
            "sort-before-merge",
            "streamable",
            "validation",
            "type",
            "use-accumulators",
        ])?;
        let items = self.attr("for-each-item");
        let uris = self.attr("for-each-source");
        if items.is_some() && (uris.is_some() || self.attr("streamable").is_some())
            || uris.is_none() && self.attr("use-accumulators").is_some()
        {
            return Err(error("XTSE3195", "incompatible merge source attributes"));
        }
        let name = self.attr("name").map(str::trim);
        if let Some(n) = name
            && !crate::import::ncname(n)
        {
            return Err(error("XTSE0020", n));
        }
        let sc = self.context()?;
        let select = xpath(&sc, self.require("select")?)?;
        let mut keys = vec![];
        for pre in self.content() {
            if !self
                .doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "merge-key")
            {
                return Err(error("XTSE0010", "expected xsl:merge-key"));
            }
            keys.push(Self { pre, ..self }.sort_key(depth, keys.is_empty(), true)?);
        }
        if keys.is_empty() {
            return Err(error("XTSE0010", "missing xsl:merge-key"));
        }
        if self
            .attr("use-accumulators")
            .is_some_and(|v| !v.trim().is_empty())
        {
            return Err(unsupported("merge accumulators"));
        }
        Ok(MergeSource {
            name: name.map(str::to_owned),
            select,
            keys,
            anchors: items.or(uris).map(|s| xpath(&sc, s)).transpose()?,
            relative_base: self
                .option("base")
                .filter(|base| !base.contains(':'))
                .and_then(|base| base.rsplit_once('/'))
                .map(|(dir, _)| format!("{dir}/"))
                .unwrap_or_default(),
            load: uris.map(|_| xpath(&sc, "doc(.)")).transpose()?,
            validation: self.validation()?,
            sort: self.flag("sort-before-merge")?,
            snapshot: self.flag("streamable")?,
        })
    }
}
