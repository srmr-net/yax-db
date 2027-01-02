use super::*;
use crate::import::ncname;
use Constructor::*;
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";

impl Construction {
    pub(super) fn tag<'a>(&self, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<Tag> {
        let name = expand(&self.name, f, g)?;
        let name = name.trim();
        let attr = self.kind == Attribute;
        let invalid = || error(if attr { "XTDE0850" } else { "XTDE0820" }, name);
        let (prefix, local) = if let Some((p, l)) = name.split_once(':') {
            if !ncname(p) {
                return Err(invalid());
            }
            (p, l)
        } else {
            ("", name)
        };
        if !ncname(local) {
            return Err(invalid());
        }
        if attr && name == "xmlns" && self.namespace.is_none() {
            return Err(error("XTDE0855", name));
        }
        let mut prefix = prefix.to_owned();
        let uri = if let Some(parts) = &self.namespace {
            expand(parts, f, g)?
        } else if prefix == "xml" {
            XML.into()
        } else if attr && prefix.is_empty() {
            String::new()
        } else if let Some((_, u)) = self.options.namespaces.iter().find(|(p, _)| *p == prefix) {
            u.clone()
        } else if prefix.is_empty() {
            String::new()
        } else {
            return Err(error(if attr { "XTDE0860" } else { "XTDE0830" }, name));
        };
        if uri == XMLNS {
            return Err(error(if attr { "XTDE0865" } else { "XTDE0835" }, uri));
        }
        if uri.is_empty() {
            prefix.clear();
        } else if uri == XML {
            prefix = "xml".into();
        } else if matches!(prefix.as_str(), "xml" | "xmlns") || attr && prefix.is_empty() {
            prefix = "ns0".into();
        }
        if attr && local == "xmlns" && uri.is_empty() {
            return Err(error("XTDE0855", name));
        }
        Ok(Tag {
            local: local.into(),
            prefix,
            uri,
        })
    }
}

// Simple content joins atomic values but coalesces adjacent text nodes,
// including when the nodes arrive in different reader batches.
#[derive(Default)]
pub(super) struct SimpleContent {
    pub(super) text: String,
    started: bool,
    previous_text: bool,
}
impl SimpleContent {
    pub(super) fn append(&mut self, values: Sequence<'_>, separator: &str) -> Result<()> {
        for item in crate::query::flatten_arrays(&values) {
            let is_text = matches!(&item,Item::Node(n) if matches!(n.kind(),NodeKind::Value(ValueKind::Text)));
            if is_text && item.string_value().is_empty() {
                continue;
            }
            for a in item
                .atomized_values()
                .map_err(|code| error(code.to_string(), "cannot atomize constructor content"))?
            {
                if self.started && !(is_text && self.previous_text) {
                    self.text.push_str(separator);
                }
                self.text.push_str(&a.string_value());
                self.started = true;
                self.previous_text = is_text;
            }
        }
        Ok(())
    }
}

impl Executable {
    pub(super) fn nested<'a>(
        &self,
        body: &[Instruction],
        f: Focus<'a>,
        g: &Globals<'_, 'a>,
        raw: bool,
    ) -> Result<Sequence<'a>> {
        let mut temporary = g.clone();
        temporary.destinations = None;
        temporary.output_uri = None;
        self.content_sequence(body, f, &temporary, raw)
    }
    pub(super) fn content_sequence<'a>(
        &self,
        body: &[Instruction],
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
        raw: bool,
    ) -> Result<Sequence<'a>> {
        f.depth += 1;
        if f.depth > 4096 {
            return Err(unsupported("template depth limit"));
        }
        stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
            self.render(Frame::Body(body, f), g, raw)?.value()
        })
    }
    fn simple<'a>(&self, c: &Construction, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<String> {
        let values = if let Some(q) = &c.select {
            if let Some(value) = g.header_text(q) {
                return Ok(value.to_owned());
            }
            f.evaluate(q, g)?
        } else {
            if c.temporary_content {
                self.nested(&c.body, f.clone(), g, true)?
            } else {
                self.content_sequence(&c.body, f.clone(), g, true)?
            }
        };
        let separator = if let Some(s) = &c.separator {
            expand(s, f, g)?
        } else if c.select.is_some() || matches!(c.kind, Comment | Pi | Namespace) {
            " ".into()
        } else {
            String::new()
        };
        Self::simple_content(values, &separator)
    }
    pub(super) fn simple_content(values: Sequence<'_>, separator: &str) -> Result<String> {
        let mut content = SimpleContent::default();
        content.append(values, separator)?;
        Ok(content.text)
    }
    pub(super) fn build<'a, 's>(
        &'s self,
        c: &'s Construction,
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
        out: &mut Output<'a>,
        stack: &mut Vec<Frame<'s, 'a>>,
    ) -> Result<()> {
        self.begin_result(&c.options, out, stack);
        match c.kind {
            CopyOf if c.copy_accumulators && out.raw() => {
                let mut items = f.evaluate(c.select.as_ref().unwrap(), g)?;
                for item in &mut items {
                    if let Item::Node(n) = item {
                        let copy = n
                            .copied(c.preserve)
                            .map_err(|code| error(code.to_string(), "cannot copy node"))?;
                        g.copy_accumulators(n, &copy);
                        *n = copy;
                    }
                }
                out.sequence(items)?;
            }
            CopyOf => out.append(f.evaluate(c.select.as_ref().unwrap(), g)?, true, c.preserve)?,
            Copy => {
                if let Some(q) = &c.select {
                    let mut items = f.evaluate(q, g)?;
                    if items.is_empty() {
                        return Ok(());
                    }
                    if items.len() != 1 {
                        return Err(error("XTTE3180", "xsl:copy expects at most one item"));
                    }
                    f = f.at(items.pop().unwrap(), 1, 1);
                }
                let item = f
                    .item
                    .as_ref()
                    .ok_or_else(|| error("XTTE0945", "absent context item"))?;
                if let Item::Node(node) = item {
                    match node.kind() {
                        NodeKind::Element(_) => {
                            out.start_copy(node, c.preserve, c.options.inherit)?;
                            self.apply_sets(&c.options.sets, &f, g, out)?;
                            stack.push(Frame::End);
                            stack.push(Frame::Body(&c.body, f));
                        }
                        NodeKind::Document => {
                            out.sequence(self.content_sequence(&c.body, f, g, false)?)?
                        }
                        _ => out.append(vec![item.clone()], true, c.preserve)?,
                    }
                } else {
                    out.sequence(vec![item.clone()])?;
                }
            }
            Element => {
                let name = c.tag(&f, g)?;
                let options = ElementOptions {
                    inherit: c.options.inherit,
                    ..Default::default()
                };
                out.start(name.name(), &options)?;
                self.apply_sets(&c.options.sets, &f, g, out)?;
                stack.push(Frame::End);
                stack.push(Frame::Body(&c.body, f));
            }
            Attribute => out.attribute(c.tag(&f, g)?.name(), &self.simple(c, &f, g)?)?,
            Namespace => {
                let prefix = expand(&c.name, &f, g)?;
                let prefix = prefix.trim();
                if prefix == "xmlns" || !prefix.is_empty() && !ncname(prefix) {
                    return Err(error("XTDE0920", prefix));
                }
                let uri = self.simple(c, &f, g)?;
                if uri.is_empty() {
                    return Err(error("XTDE0930", "empty namespace URI"));
                }
                if uri == XMLNS {
                    return Err(error("XTDE0905", uri));
                }
                if !crate::storage::valid_declaration(prefix, &uri) {
                    return Err(error("XTDE0925", prefix));
                }
                out.namespace(prefix, &uri)?;
            }
            Document => out.sequence(self.content_sequence(&c.body, f, g, false)?)?,
            Comment => {
                let mut text = String::new();
                for ch in self.simple(c, &f, g)?.chars() {
                    if ch == '-' && text.ends_with('-') {
                        text.push(' ');
                    }
                    text.push(ch);
                }
                if text.ends_with('-') {
                    text.push(' ');
                }
                out.markup(None, &text)?;
            }
            Pi => {
                let target = expand(&c.name, &f, g)?;
                let target = target.trim();
                if !ncname(target) || target.eq_ignore_ascii_case("xml") {
                    return Err(error("XTDE0890", target));
                }
                let data = self
                    .simple(c, &f, g)?
                    .trim_start_matches([' ', '\t', '\r', '\n'])
                    .replace("?>", "? >");
                out.markup(Some(target), &data)?;
            }
            Value => out.text(&self.simple(c, &f, g)?)?,
        }
        Ok(())
    }
}

impl Executable {
    pub(super) fn begin_result<'s, 'a>(
        &self,
        options: &ElementOptions,
        out: &mut Output<'a>,
        stack: &mut Vec<Frame<'s, 'a>>,
    ) {
        if options.validation == Validation::Strip {
            if !out.stripping {
                out.stripping = true;
                stack.push(Frame::EndStrip);
            }
        } else if options.validation != Validation::Preserve {
            let parent = std::mem::replace(out, Output::new(true));
            stack.push(Frame::Validate(options.validation, Box::new(parent)));
        }
    }
    pub(super) fn apply_sets<'a>(
        &self,
        names: &[QName],
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
        out: &mut Output<'a>,
    ) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let mut focus = f.clone();
        focus.locals = Default::default();
        for name in names {
            for set in &self.program.sets[name] {
                self.apply_sets(&set.uses, &focus, g, out)?;
                out.sequence(self.nested(
                    &self.program.bodies[set.body],
                    focus.clone(),
                    g,
                    true,
                )?)?;
            }
        }
        Ok(())
    }
    pub(super) fn validate<'a>(
        &self,
        validation: Validation,
        items: Sequence<'a>,
    ) -> Result<Sequence<'a>> {
        use crate::query::validation::Mode;
        let mode = match validation {
            Validation::Strict => Mode::Strict,
            Validation::Lax => Mode::Lax,
            Validation::Type(id) => Mode::Type(id),
            Validation::Strip | Validation::Preserve => return Ok(items),
        };
        items
            .into_iter()
            .map(|item| {
                let Item::Node(node) = item else {
                    return Ok(item);
                };
                match node.kind() {
                    NodeKind::Value(ValueKind::Attribute(_)) => {
                        let pre = node.pre();
                        let name = node.document().name(pre).unwrap();
                        let explicit = if let Mode::Type(id) = mode {
                            Some(id)
                        } else {
                            None
                        };
                        let declared = self.program.schemas.attribute(name.uri, name.local);
                        if explicit.is_none() && mode == Mode::Strict && declared.is_none() {
                            return Err(error("XTTE1512", name.local));
                        }
                        if let Some(id) = explicit.or_else(|| declared.map(|d| d.type_id)) {
                            if self
                                .program
                                .schemas
                                .definition(id)
                                .is_some_and(|t| t.complex)
                            {
                                return Err(error("XTTE1535", name.local));
                            }
                            if self
                                .program
                                .schemas
                                .namespace_sensitive(&self.program.schemas.annotation_key(id))
                            {
                                return Err(error("XTTE1545", name.local));
                            }
                        }
                        let types = self
                            .program
                            .schemas
                            .validate_attribute(
                                pre,
                                name,
                                &node.string_value(),
                                explicit,
                                mode == Mode::Lax,
                            )
                            .map_err(|msg| {
                                error(
                                    if explicit.is_some() {
                                        "XTTE1540"
                                    } else if mode == Mode::Lax {
                                        "XTTE1515"
                                    } else {
                                        "XTTE1510"
                                    },
                                    msg,
                                )
                            })?;
                        Ok(Item::Node(node.with_types(types.into())))
                    }
                    NodeKind::Document | NodeKind::Element(_) => mode
                        .validate_node(&self.program.schemas, &[Item::Node(node)], true)
                        .map(Item::Node)
                        .map_err(|(code, msg)| {
                            error(
                                match code {
                                    crate::query::ErrorCode::XQDY0061 => "XTTE1550",
                                    crate::query::ErrorCode::XTTE1555 => "XTTE1555",
                                    crate::query::ErrorCode::XQDY0084 => "XTTE1512",
                                    _ if mode == Mode::Lax => "XTTE1515",
                                    _ if matches!(mode, Mode::Type(_)) => "XTTE1540",
                                    _ => "XTTE1510",
                                },
                                msg,
                            )
                        }),
                    _ => Ok(Item::Node(node)),
                }
            })
            .collect()
    }
}
