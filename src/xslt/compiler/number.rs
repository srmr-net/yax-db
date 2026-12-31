use super::*;

impl Element<'_> {
    pub(super) fn number(self, sc: &StaticContext) -> Result<Instruction> {
        self.check(&[
            "value",
            "select",
            "level",
            "count",
            "from",
            "start-at",
            "format",
            "lang",
            "letter-value",
            "ordinal",
            "grouping-size",
            "grouping-separator",
        ])?;
        if self.content().next().is_some() {
            return Err(error("XTSE0260", "xsl:number must be empty"));
        }
        if self.attr("value").is_some()
            && ["level", "count", "from", "select"]
                .iter()
                .any(|k| self.attr(k).is_some())
        {
            return Err(error(
                "XTSE0975",
                "value excludes select, level, count and from",
            ));
        }
        let level = match self.attr("level").unwrap_or("single").trim() {
            "single" => Level::Single,
            "multiple" => Level::Multiple,
            "any" => Level::Any,
            other => return Err(error("XTSE0020", other)),
        };
        let patterns = |key: &str| -> Result<Vec<Pattern>> {
            let Some(source) = self.attr(key) else {
                return Ok(vec![]);
            };
            patterns::split(source, '|')?
                .into_iter()
                .map(|part| {
                    Pattern::compile(
                        sc,
                        self.option("xpath-default-namespace").unwrap_or(""),
                        part,
                    )
                    .map(|(p, _)| p)
                })
                .collect()
        };
        let attr = |key: &str, default: &str| avt(sc, self.attr(key).unwrap_or(default));
        let start = attr("start-at", "1")?;
        if let Some(raw) = self.attr("start-at")
            && !raw.contains(['{', '}'])
            && Number::offsets(raw).is_none()
        {
            return Err(error("XTSE0020", raw));
        }
        let grouping = match (self.attr("grouping-size"), self.attr("grouping-separator")) {
            (Some(size), Some(sep)) => Some((avt(sc, size)?, avt(sc, sep)?)),
            _ => None,
        };
        Ok(Instruction::Number(Box::new(Number {
            value: self.attr("value").map(|v| xpath(sc, v)).transpose()?,
            select: self.attr("select").map(|v| xpath(sc, v)).transpose()?,
            count: patterns("count")?,
            from: patterns("from")?,
            level,
            format: attr("format", "1")?,
            start,
            lang: attr("lang", "en")?,
            letter: attr("letter-value", "traditional")?,
            ordinal: attr("ordinal", "")?,
            grouping,
        })))
    }
}
