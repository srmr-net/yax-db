//! A typed binding captures the sequence itself. Untyped constructors and
//! principal results build a document, merging text and spacing adjacent atoms.
use super::*;

pub(super) struct Output<'a> {
    pub builder: DocumentBuilder,
    pending: String,
    atomic: bool,
    depth: usize,
    items: Option<Sequence<'a>>,
}
impl<'a> Output<'a> {
    pub fn new(raw: bool) -> Self {
        Self {
            builder: DocumentBuilder::fragment(),
            pending: String::new(),
            atomic: false,
            depth: 0,
            items: raw.then(Vec::new),
        }
    }
    fn flush(&mut self) -> Result<()> {
        if !self.pending.is_empty() {
            self.builder.text(&self.pending)?;
            self.pending.clear();
        }
        self.atomic = false;
        Ok(())
    }
    pub fn start(&mut self, name: Name<'_>) -> Result<()> {
        self.flush()?;
        self.builder.start_element(name)?;
        self.depth += 1;
        Ok(())
    }
    pub fn end(&mut self) -> Result<()> {
        self.flush()?;
        self.builder.end_element()?;
        self.depth -= 1;
        if self.depth == 0
            && let Some(items) = &mut self.items
        {
            let doc = std::mem::replace(&mut self.builder, DocumentBuilder::fragment()).finish()?;
            items.push(Item::Node(Node::generated(doc, 1)));
        }
        Ok(())
    }
    pub fn text(&mut self, s: &str) -> Result<()> {
        if self.depth == 0
            && let Some(items) = &mut self.items
        {
            let mut builder = DocumentBuilder::fragment();
            builder.text(s)?;
            items.push(Item::Node(Node::generated(builder.finish()?, 1)));
        } else {
            self.atomic = false;
            self.pending.push_str(s);
        }
        Ok(())
    }
    pub fn sequence(&mut self, values: Sequence<'a>) -> Result<()> {
        if self.depth == 0
            && let Some(items) = &mut self.items
        {
            items.extend(values);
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
                Item::Node(n) if n.kind() == NodeKind::Document => {
                    for i in children(n.document(), n.pre()) {
                        self.sequence(vec![Item::Node(n.at(i))])?;
                    }
                }
                Item::Node(n) if matches!(n.kind(), NodeKind::Value(ValueKind::Text)) => {
                    self.text(&n.string_value())?
                }
                Item::Node(n) => {
                    self.flush()?;
                    n.copy_into(&mut self.builder)?;
                }
                Item::Function(_) => return Err(error("XTDE0450", "function item in document")),
            }
        }
        Ok(())
    }
    pub fn document(mut self) -> Result<Document> {
        self.flush()?;
        Ok(self.builder.finish()?)
    }
    pub fn value(self) -> Result<Sequence<'a>> {
        if let Some(items) = self.items {
            return Ok(items);
        }
        Ok(vec![Item::Node(Node::generated(self.document()?, 0))])
    }
}
