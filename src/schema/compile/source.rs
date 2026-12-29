//! Parsed XSD document wrapper, element cursor, and schema-level defaults.
use super::{
    Document, EXTENSION, Invalid, LIST, NodeKind, QName, RESTRICTION, Result, SUBSTITUTION, UNION,
    XSD, methods, name, ncname,
};

#[derive(Clone, Copy)]
pub(in crate::schema) struct Element<'a>(pub(super) &'a Source, pub(super) usize);
impl<'a> Element<'a> {
    pub(in crate::schema) fn kind(self) -> Result<&'a str> {
        let n = self
            .0
            .doc
            .name(self.1)
            .ok_or_else(|| Invalid("expected XSD component".into()))?;
        if n.uri != XSD {
            return Err(Invalid(format!("expected XSD component, found {n:?}")));
        }
        Ok(n.local)
    }
    pub(in crate::schema) fn attr(self, key: &str) -> Option<&'a str> {
        self.0.doc.table().attributes(self.1)?.find_map(|i| {
            let n = self.0.doc.name(i)?;
            if n.uri.is_empty() && n.local == key {
                self.0.doc.value(i)
            } else {
                None
            }
        })
    }
    pub(in crate::schema) fn required(self, key: &str) -> Result<&'a str> {
        self.attr(key)
            .ok_or_else(|| Invalid(format!("missing {key} at node {}", self.1)))
    }
    pub(super) fn boolean(self, key: &str) -> Result<bool> {
        match self.attr(key).unwrap_or("false") {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(Invalid(format!("invalid {key}"))),
        }
    }
    pub(in crate::schema) fn children(self) -> impl Iterator<Item = Self> {
        let table = self.0.doc.table();
        std::iter::successors(table.first_child(self.1), move |&p| table.next_sibling(p))
            .filter(move |&p| matches!(table.records()[p].kind(), NodeKind::Element(_)))
            .map(move |p| Self(self.0, p))
            .filter(|c| c.kind().ok() != Some("annotation"))
    }
    pub(in crate::schema) fn qname(self, s: &str) -> Result<QName> {
        let s = s.trim();
        let (prefix, local) = s.split_once(':').unwrap_or(("", s));
        if !ncname(local) || (s.contains(':') && !ncname(prefix)) {
            return Err(Invalid(format!("invalid QName {s}")));
        }
        if prefix == "xml" {
            return Ok(name("http://www.w3.org/XML/1998/namespace", local));
        }
        let uri = self
            .0
            .doc
            .namespace_scope(self.1)
            .find(|(p, _)| *p == prefix)
            .map(|(_, u)| u)
            .or_else(|| prefix.is_empty().then_some(""))
            .ok_or_else(|| Invalid(format!("unbound prefix {prefix}")))?;
        // Chameleon includes adopt the including namespace for component
        // references that would otherwise have no namespace.
        let uri = if uri.is_empty() && self.0.adopted {
            &self.0.target
        } else {
            uri
        };
        Ok(name(uri, local))
    }
}

pub(super) fn qualified(form: &str) -> Result<bool> {
    match form {
        "qualified" => Ok(true),
        "unqualified" => Ok(false),
        _ => Err(Invalid(format!("invalid form {form}"))),
    }
}

#[derive(Debug, Default)]
pub(super) struct SchemaDefaults {
    pub(super) final_default: u8,
    pub(super) block_default: u8,
    pub(super) elements_qualified: bool,
    pub(super) attributes_qualified: bool,
}
#[derive(Debug)]
pub(in crate::schema) struct Source {
    pub(in crate::schema) doc: Document,
    pub(in crate::schema) target: String,
    pub(super) adopted: bool,
    pub(super) defaults: SchemaDefaults,
    pub(in crate::schema) digest: String,
}
impl Source {
    pub(in crate::schema) fn parse(xml: &str, adopt: Option<&str>) -> Result<Self> {
        use sha2::{Digest, Sha256};
        let mut source = Self {
            doc: Document::from_xml(xml)?,
            target: String::new(),
            adopted: false,
            defaults: SchemaDefaults::default(),
            digest: format!("{:x}", Sha256::digest(xml.as_bytes())),
        };
        let root = source.root()?;
        let target = root.attr("targetNamespace");
        if matches!(target, Some(XSD | "")) {
            return Err(Invalid("invalid target namespace".into()));
        }
        let defaults = SchemaDefaults {
            final_default: methods(
                root.attr("finalDefault"),
                EXTENSION | RESTRICTION | LIST | UNION,
                0,
            )?,
            block_default: methods(
                root.attr("blockDefault"),
                EXTENSION | RESTRICTION | SUBSTITUTION,
                0,
            )?,
            elements_qualified: qualified(
                root.attr("elementFormDefault").unwrap_or("unqualified"),
            )?,
            attributes_qualified: qualified(
                root.attr("attributeFormDefault").unwrap_or("unqualified"),
            )?,
        };
        let adopted = target.is_none() && adopt.is_some_and(|ns| !ns.is_empty());
        source.target = target.or(adopt).unwrap_or("").to_owned();
        source.adopted = adopted;
        source.defaults = defaults;
        Ok(source)
    }
    pub(in crate::schema) fn root(&self) -> Result<Element<'_>> {
        if self.doc.table().records().is_empty() {
            return Err(Invalid("missing schema".into()));
        }
        let root = Element(self, 0)
            .children()
            .next()
            .ok_or_else(|| Invalid("missing schema".into()))?;
        if root.kind()? != "schema" {
            return Err(Invalid("expected xs:schema".into()));
        }
        Ok(root)
    }
}
impl<'d> Element<'d> {
    pub(in crate::schema) fn key(self) -> (u64, usize) {
        (self.0.doc.tree_order, self.1)
    }
    pub(in crate::schema) fn xml_base(self) -> Option<&'d str> {
        self.0.doc.table().attributes(self.1)?.find_map(|i| {
            let n = self.0.doc.name(i)?;
            (n.uri == "http://www.w3.org/XML/1998/namespace" && n.local == "base")
                .then(|| self.0.doc.value(i))
                .flatten()
        })
    }
}

pub(crate) fn target_namespace(xml: &str) -> Result<String> {
    Ok(Source::parse(xml, None)?.target)
}
