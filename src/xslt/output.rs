//! Result trees buffer an element's attributes until the first child so later
//! attributes can replace earlier ones. Raw sequences retain node identities.
use super::*;
use std::collections::BTreeMap;

type Annotation = (std::sync::Arc<crate::schema::Validated>, usize);

struct Header {
    isolate: bool,
    element: Tag,
    namespaces: BTreeMap<String, String>,
    attrs: Vec<(Tag, String, Option<Annotation>)>,
}

fn fix_prefix(tag: &mut Tag, bindings: &BTreeMap<String, String>, attribute: bool) {
    if (attribute && tag.prefix.is_empty())
        || bindings.get(&tag.prefix).is_some_and(|uri| *uri != tag.uri)
    {
        tag.prefix = bindings
            .iter()
            .find(|(p, u)| !p.is_empty() && **u == tag.uri)
            .map(|(p, _)| p.clone())
            .unwrap_or_else(|| {
                (if attribute { 1 } else { 0 }..)
                    .map(|i| {
                        if tag.prefix.is_empty() {
                            format!("ns{i}")
                        } else {
                            format!("{}_{i}", tag.prefix)
                        }
                    })
                    .find(|p| !bindings.contains_key(p))
                    .unwrap()
            });
    }
}

pub(super) struct Output<'a> {
    builder: DocumentBuilder,
    types: crate::schema::Validated,
    pub(super) stripping: bool,
    header: Option<Header>,
    pending: String,
    atomic: bool,
    normalizing: bool,
    inherit: Vec<bool>,
    items: Option<Sequence<'a>>,
}
impl<'a> Output<'a> {
    pub fn new(raw: bool) -> Self {
        Self {
            builder: DocumentBuilder::fragment(),
            types: Default::default(),
            stripping: false,
            header: None,
            pending: String::new(),
            atomic: false,
            normalizing: false,
            inherit: vec![],
            items: raw.then(Vec::new),
        }
    }
    pub fn result(raw: bool, normalizing: bool) -> Self {
        Self {
            normalizing,
            ..Self::new(raw)
        }
    }
    pub(super) fn raw(&self) -> bool {
        self.inherit.is_empty() && self.items.is_some()
    }
    pub(super) fn batch_ready(&self) -> bool {
        self.header.is_none() || !self.pending.is_empty()
    }
    pub(super) fn atomic_run(&self) -> bool {
        self.atomic
    }
    pub(super) fn resume_batch(&mut self, atomic: bool) -> Result<()> {
        self.flush()?;
        self.atomic = atomic;
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        if let Some(mut h) = self.header.take() {
            // Namespace nodes take precedence over prefix preferences on names.
            fix_prefix(&mut h.element, &h.namespaces, false);
            let pre = self.builder.start_element(h.element.name())?;
            if h.isolate {
                self.builder.isolate_namespaces(pre);
            }
            for (p, u) in &h.namespaces {
                self.builder.declare(pre, p, u)?;
            }
            h.namespaces.insert(h.element.prefix, h.element.uri);
            for (mut a, v, typed) in h.attrs {
                if !a.uri.is_empty() {
                    fix_prefix(&mut a, &h.namespaces, true);
                    h.namespaces.insert(a.prefix.clone(), a.uri.clone());
                }
                let dest = self.builder.attribute(a.name(), &v)?;
                if let Some((types, source)) = typed {
                    self.types.copy_range(&types, source, dest, 1);
                }
            }
        }
        if !self.pending.is_empty() {
            self.builder.text(&self.pending)?;
            self.pending.clear();
        }
        self.atomic = false;
        Ok(())
    }
    pub fn start(&mut self, name: Name<'_>, options: &ElementOptions) -> Result<()> {
        self.flush()?;
        let isolate = self.inherit.last() == Some(&false);
        self.types
            .constructed_element(self.builder.next_pre(), self.stripping);
        self.inherit.push(options.inherit);
        self.header = Some(Header {
            isolate,
            element: name.into(),
            namespaces: BTreeMap::new(),
            attrs: vec![],
        });
        for (p, u) in &options.namespaces {
            self.namespace(p, u)?;
        }
        Ok(())
    }
    pub fn start_copy(&mut self, node: &Node<'_>, preserve: bool, inherit: bool) -> Result<()> {
        let d = node.document();
        let pre = node.pre();
        self.start(
            d.name(pre).unwrap(),
            &ElementOptions {
                inherit,
                ..Default::default()
            },
        )?;
        if preserve {
            let mut seen = std::collections::HashSet::new();
            for (p, u) in d.namespace_scope(pre) {
                if seen.insert(p) && !u.is_empty() && p != "xml" {
                    self.namespace(p, u)?;
                }
            }
        }
        Ok(())
    }
    pub fn end(&mut self) -> Result<()> {
        self.flush()?;
        self.builder.end_element()?;
        self.inherit.pop();
        if self.raw() {
            self.detach(1)?;
        }
        Ok(())
    }
    fn detach(&mut self, pre: usize) -> Result<()> {
        let doc = std::mem::replace(&mut self.builder, DocumentBuilder::fragment()).finish()?;
        let mut node = Node::generated(doc, pre);
        if !self.types.types.is_empty() || !self.types.stripped_ids.is_empty() {
            node = node.with_types(std::mem::take(&mut self.types).into());
        }
        self.items.as_mut().unwrap().push(Item::Node(node));
        Ok(())
    }
    fn open(&mut self) -> Result<&mut Header> {
        if self.inherit.is_empty() {
            return Err(error("XTDE0420", "attribute or namespace in document"));
        }
        if !self.pending.is_empty() {
            return Err(error("XTDE0410", "attribute or namespace after text"));
        }
        self.header
            .as_mut()
            .ok_or_else(|| error("XTDE0410", "attribute or namespace after child"))
    }
    pub fn attribute(&mut self, name: Name<'_>, value: &str) -> Result<()> {
        if self.raw() {
            self.builder.start_element(Name::unqualified("owner"))?;
            let pre = self.builder.attribute(name, value)?;
            self.builder.end_element()?;
            return self.detach(pre);
        }
        let h = self.open()?;
        Self::put_attribute(h, name, value, None);
        Ok(())
    }
    fn put_attribute(h: &mut Header, name: Name<'_>, value: &str, typed: Option<Annotation>) {
        let attr = (name.into(), value.into(), typed);
        if let Some(slot) = h
            .attrs
            .iter_mut()
            .find(|(t, _, _)| t.local == name.local && t.uri == name.uri)
        {
            *slot = attr;
        } else {
            h.attrs.push(attr);
        }
    }
    pub fn namespace(&mut self, prefix: &str, uri: &str) -> Result<()> {
        if self.raw() {
            let pre = self.builder.namespace_node(prefix, uri)?;
            return self.detach(pre);
        }
        let h = self.open()?;
        if prefix.is_empty() && h.element.uri.is_empty() {
            return Err(error(
                "XTDE0440",
                "default namespace on an unqualified element",
            ));
        }
        if h.namespaces.get(prefix).is_some_and(|u| u != uri) {
            return Err(error("XTDE0430", "conflicting namespace bindings"));
        }
        h.namespaces.insert(prefix.into(), uri.into());
        Ok(())
    }
    pub fn markup(&mut self, target: Option<&str>, value: &str) -> Result<()> {
        self.flush()?;
        let pre = if let Some(target) = target {
            self.builder.processing_instruction(target, value)?
        } else {
            self.builder.comment(value)?
        };
        if self.raw() {
            self.detach(pre)?;
        }
        Ok(())
    }
    pub fn text(&mut self, s: &str) -> Result<()> {
        if self.raw() {
            let pre = self.builder.text(s)?;
            self.detach(pre)?;
        } else {
            self.atomic = false;
            self.pending.push_str(s);
        }
        Ok(())
    }
    pub fn sequence(&mut self, values: Sequence<'a>) -> Result<()> {
        self.append(values, false, true)
    }
    pub fn append(&mut self, values: Sequence<'a>, copy: bool, preserve: bool) -> Result<()> {
        let mut values = values;
        if self.stripping {
            for item in &mut values {
                if let Item::Node(n) = item
                    && let Some(types) = n.types.take()
                {
                    let mut stripped = crate::schema::Validated::default();
                    let end =
                        n.pre() + n.document().table().records()[n.pre()].subtree_size() as usize;
                    for pre in n.pre()..end {
                        if let Some(values) = types
                            .values
                            .get(&pre)
                            .or_else(|| types.stripped_ids.get(&pre))
                            && values
                                .iter()
                                .any(|v| matches!(v.type_name(), "ID" | "IDREF"))
                        {
                            stripped.stripped_ids.insert(pre, values.clone());
                        }
                    }
                    if !stripped.stripped_ids.is_empty() {
                        n.types = Some(stripped.into());
                    }
                }
            }
        }
        if self.raw() {
            let items = self.items.as_mut().unwrap();
            for item in values {
                items.push(match item {
                    Item::Node(n) if copy => Item::Node(
                        n.copied(preserve)
                            .map_err(|code| error(code.to_string(), "cannot copy node"))?,
                    ),
                    other => other,
                });
            }
            return Ok(());
        }
        let values = if values
            .iter()
            .any(|v| matches!(v, Item::Function(f) if f.as_array().is_some()))
        {
            crate::query::flatten_arrays(&values)
        } else {
            values
        };
        for item in values {
            match item {
                Item::Atomic(a) => {
                    if self.atomic {
                        self.pending.push(' ');
                    }
                    self.pending.push_str(&a.string_value());
                    self.atomic = true;
                }
                Item::Node(n) => match n.kind() {
                    NodeKind::Document => {
                        // A document separates atomic runs in the raw result, even
                        // if it contributes no children during normalization.
                        if self.normalizing && self.inherit.is_empty() {
                            self.atomic = false;
                        }
                        for i in children(n.document(), n.pre()) {
                            self.append(vec![Item::Node(n.at(i))], copy, preserve)?;
                        }
                    }
                    NodeKind::Value(ValueKind::Text) => self.text(&n.string_value())?,
                    NodeKind::Value(ValueKind::Attribute(_)) => {
                        let name = n.document().name(n.pre()).unwrap();
                        let typed = n.types.clone().map(|types| (types, n.pre()));
                        Self::put_attribute(self.open()?, name, &n.string_value(), typed);
                    }
                    NodeKind::Value(ValueKind::Namespace(_)) => self.namespace(
                        n.document().name(n.pre()).map_or("", |q| q.local),
                        &n.string_value(),
                    )?,
                    _ => {
                        self.flush()?;
                        let dest = self.builder.next_pre();
                        n.copy_into(
                            &mut self.builder,
                            preserve,
                            self.inherit.last() != Some(&false),
                        )?;
                        if let Some(types) = &n.types {
                            self.types.copy_range(
                                types,
                                n.pre(),
                                dest,
                                self.builder.next_pre() - dest,
                            );
                        }
                    }
                },
                Item::Function(_) if self.normalizing && self.inherit.is_empty() => {
                    return Err(error("SENR0001", "cannot serialize a function item"));
                }
                Item::Function(_) => return Err(error("XTDE0450", "function item in document")),
            }
        }
        Ok(())
    }
    pub fn has_output(&self) -> bool {
        self.items.as_ref().is_some_and(|items| !items.is_empty())
            || !self.inherit.is_empty()
            || !self.pending.is_empty()
            || self.header.is_some()
    }
    pub fn is_empty_result(self) -> Result<bool> {
        if let Some(items) = self.items {
            return Ok(items.is_empty());
        }
        Ok(self.document()?.table().records().len() == 1)
    }
    pub fn document(mut self) -> Result<Document> {
        self.flush()?;
        let mut doc = self.builder.finish()?;
        if !self.types.types.is_empty() || !self.types.stripped_ids.is_empty() {
            doc.annotations = Some(self.types.into());
        }
        Ok(doc)
    }
    pub fn value(self) -> Result<Sequence<'a>> {
        self.value_at(None)
    }
    pub fn value_at(self, uri: Option<&str>) -> Result<Sequence<'a>> {
        if let Some(items) = self.items {
            return Ok(items);
        }
        let doc = self.document()?;
        let types = doc.annotations.clone();
        let mut node = Node::generated(doc, 0).with_base(uri.map(Into::into));
        node.types = types;
        Ok(vec![Item::Node(node)])
    }
}
