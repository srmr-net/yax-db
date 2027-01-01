use super::*;

fn yes(value: Option<&str>) -> Result<bool> {
    match value.map(str::trim) {
        None | Some("yes" | "1" | "true") => Ok(true),
        Some("no" | "0" | "false") => Ok(false),
        Some(v) => Err(error("XTSE0020", v)),
    }
}
impl Element<'_> {
    pub(super) fn scope(self) -> Vec<(String, String)> {
        let mut seen = std::collections::HashSet::new();
        self.doc
            .namespace_scope(self.pre)
            .filter(|(p, _)| seen.insert(*p))
            .map(|(p, u)| (p.into(), u.into()))
            .collect()
    }
    pub(super) fn literal_options(self) -> Result<ElementOptions> {
        let inherit = yes(self
            .attrs()
            .find(|(a, _)| a.uri == XSL && a.local == "inherit-namespaces")
            .map(|(_, v)| v))?;
        let mut namespaces = self.scope();
        namespaces.retain(|(p, u)| {
            p != "xml" && u != XSL && !u.is_empty() && !self.filter.extensions.contains(u)
        });
        let mut ancestor = Some(self);
        while let Some(e) = ancestor {
            let attr_uri = if e.name().uri == XSL { "" } else { XSL };
            if let Some((_, value)) = e
                .attrs()
                .find(|(a, _)| a.uri == attr_uri && a.local == "exclude-result-prefixes")
            {
                for token in value.split_ascii_whitespace() {
                    if token == "#all" {
                        namespaces.clear();
                        break;
                    }
                    let prefix = if token == "#default" { "" } else { token };
                    let uri = e
                        .doc
                        .namespace_scope(e.pre)
                        .find(|(p, _)| *p == prefix)
                        .map(|(_, u)| u)
                        .ok_or_else(|| error("XTSE0808", prefix))?;
                    namespaces.retain(|(_, u)| u != uri);
                }
            }
            ancestor = e
                .doc
                .table()
                .parent(e.pre)
                .filter(|&p| p != 0)
                .map(|pre| Self { pre, ..e });
        }
        self.alias_namespaces(&mut namespaces);
        Ok(ElementOptions {
            sets: self.used_sets()?,
            validation: self.validation()?,
            inherit,
            namespaces,
        })
    }
    pub(super) fn construction(self, sc: &StaticContext, depth: usize) -> Result<Instruction> {
        use Constructor::*;
        let (kind, allowed): (Constructor, &[&str]) = match self.name().local {
            "copy" => (
                Copy,
                &[
                    "select",
                    "copy-namespaces",
                    "use-attribute-sets",
                    "type",
                    "inherit-namespaces",
                    "validation",
                ],
            ),
            "copy-of" => (
                CopyOf,
                &[
                    "type",
                    "select",
                    "copy-namespaces",
                    "validation",
                    "copy-accumulators",
                ],
            ),
            "element" => (
                Element,
                &[
                    "type",
                    "use-attribute-sets",
                    "name",
                    "namespace",
                    "inherit-namespaces",
                    "validation",
                ],
            ),
            "attribute" => (
                Attribute,
                &[
                    "type",
                    "name",
                    "namespace",
                    "select",
                    "separator",
                    "validation",
                ],
            ),
            "namespace" => (Namespace, &["name", "select"]),
            "comment" => (Comment, &["select"]),
            "processing-instruction" => (Pi, &["name", "select"]),
            "document" => (Document, &["validation", "type"]),
            "value-of" => (Value, &["separator"]),
            _ => unreachable!(),
        };
        self.check(allowed)?;
        let select = if kind == CopyOf {
            Some(xpath(sc, self.require("select")?)?)
        } else {
            self.attr("select").map(|s| xpath(sc, s)).transpose()?
        };
        if select.is_some() && kind != Copy && self.content().next().is_some() {
            return Err(error(
                match kind {
                    Attribute => "XTSE0840",
                    Namespace => "XTSE0910",
                    Comment => "XTSE0940",
                    Pi => "XTSE0880",
                    _ => "XTSE0260",
                },
                "select with content",
            ));
        }
        let name = if matches!(kind, Element | Attribute | Namespace | Pi) {
            avt(sc, self.require("name")?)?
        } else {
            vec![]
        };
        let namespace = self.attr("namespace").map(|s| avt(sc, s)).transpose()?;
        let separator = self.attr("separator").map(|s| avt(sc, s)).transpose()?;
        let options = ElementOptions {
            sets: self.used_sets()?,
            validation: if matches!(kind, Copy | CopyOf | Element | Attribute | Document) {
                self.validation()?
            } else {
                Validation::Preserve
            },
            inherit: yes(self.attr("inherit-namespaces"))?,
            namespaces: if matches!(kind, Element | Attribute) {
                self.scope()
            } else {
                vec![]
            },
        };
        Ok(Instruction::Build(Box::new(Construction {
            copy_accumulators: self.flag("copy-accumulators")?,
            temporary_content: self
                .option("version")
                .and_then(|v| Decimal::from_str_exact(v.trim()).ok())
                .is_some_and(|v| v < Decimal::from(3)),
            kind,
            select,
            name,
            namespace,
            separator,
            options,
            preserve: yes(self.attr("copy-namespaces"))?,
            body: self.body(depth + 1)?,
        })))
    }
}
