use super::*;

impl Element<'_> {
    pub(super) fn accumulator_names(self) -> Result<AccumulatorNames> {
        let list = self.attr("use-accumulators").unwrap_or("").trim();
        if list == "#all" {
            return Ok(self.declarations.accumulators.clone());
        }
        let mut names = AccumulatorNames::new();
        for token in list.split_ascii_whitespace() {
            let name = self.qname(token).map_err(|_| error("XTSE3300", token))?;
            if !self.declarations.accumulators.contains(&name) || !names.insert(name) {
                return Err(error("XTSE3300", token));
            }
        }
        Ok(names)
    }

    pub(super) fn accumulator(self) -> Result<Accumulator> {
        self.check(&["name", "as", "initial-value", "streamable"])?;
        self.flag("streamable")?;
        let sc = self.context()?;
        let initial = xpath(&sc, self.require("initial-value")?)?;
        let result = self
            .attr("as")
            .map(|s| BindingType::compile(&sc, s).map_err(|e| query_error(e, Some(s))))
            .transpose()?;
        let mut rules = vec![];
        for pre in self.content() {
            if !self
                .doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "accumulator-rule")
            {
                return Err(error("XTSE0010", "expected xsl:accumulator-rule"));
            }
            let e = Self { pre, ..self };
            e.check(&["match", "phase", "select"])?;
            let end = match e.attr("phase").unwrap_or("start").trim() {
                "start" => false,
                "end" => true,
                s => return Err(error("XTSE0020", s)),
            };
            let sc = e.context()?;
            let patterns = patterns::split(e.require("match")?, '|')?
                .into_iter()
                .map(|part| {
                    Pattern::compile(&sc, e.option("xpath-default-namespace").unwrap_or(""), part)
                        .map(|(p, _)| p)
                })
                .collect::<Result<Vec<_>>>()?;
            let action = match (e.attr("select"), e.content().next()) {
                (Some(_), Some(_)) => {
                    return Err(error("XTSE0010", "accumulator rule select with content"));
                }
                (Some(s), None) => Initializer::Select(xpath(&sc, s)?),
                (None, _) => Initializer::Body(e.body(0)?),
            };
            rules.push(AccumulatorRule {
                end,
                patterns,
                action,
            });
        }
        if rules.is_empty() {
            return Err(error("XTSE0010", "missing xsl:accumulator-rule"));
        }
        Ok(Accumulator {
            initial,
            result,
            rules,
        })
    }
}
