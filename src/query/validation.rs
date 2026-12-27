//! Schema imports use only sources supplied by the host.
use super::*;
use crate::{
    NodeKind, ValueKind,
    schema::{SchemaRegistry, TypeId},
};

impl StaticContext {
    pub(super) fn import_schema(&mut self, uri: &str, hints: &[String]) -> Result<(), String> {
        if self.schemas.targets.contains(uri) || uri == XS {
            return Ok(());
        }
        let mut sources = vec![];
        if hints.is_empty() {
            sources.extend(
                self.schema_sources
                    .values()
                    .filter(|(ns, _)| ns == uri)
                    .map(|(_, xml)| xml),
            );
        } else {
            for hint in hints {
                let location = functions::resolve_uri(hint, self.base_uri.as_deref())
                    .map_err(|_| "invalid schema location or missing base URI")?;
                let (target, xml) = self
                    .schema_sources
                    .get(&location)
                    .ok_or_else(|| format!("unregistered schema {location}"))?;
                if target != uri {
                    return Err(format!(
                        "schema at {location} declares a different target namespace"
                    ));
                }
                sources.push(xml);
            }
        }
        if sources.is_empty() {
            return Err(format!("no schema registered for {uri}"));
        }
        let registry = Arc::make_mut(&mut self.schemas);
        for xml in sources {
            registry.load_xsd(xml).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Strict,
    Lax,
    Type(TypeId),
    Untyped,
}
impl Mode {
    pub(super) fn evaluate<'a>(
        self,
        registry: &SchemaRegistry,
        input: &[Item<'a>],
    ) -> Result<Node<'a>, (ErrorCode, String)> {
        let bad = || (XQTY0030, "validate requires one element or document".into());
        let [Item::Node(n)] = input else {
            return Err(bad());
        };
        if !matches!(n.kind(), NodeKind::Document | NodeKind::Element(_)) {
            return Err(bad());
        }
        let node = construct::copy_root(n, CopyNamespaces::default())
            .map_err(|_| (XQDY0027, "cannot copy validation operand".into()))?;
        let doc = node.document();
        let table = doc.table();
        let mut roots = std::iter::successors(table.first_child(0), |&i| table.next_sibling(i))
            .filter(|&i| {
                !matches!(
                    table.records()[i].kind(),
                    NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_))
                )
            });
        let malformed = || (XQDY0061, "validation requires one document element".into());
        let root = roots.next().ok_or_else(malformed)?;
        if roots.next().is_some() || !matches!(table.records()[root].kind(), NodeKind::Element(_)) {
            return Err(malformed());
        }
        let name = doc.name(root).unwrap();
        if self == Mode::Untyped {
            return Ok(node);
        }
        if self == Mode::Strict && registry.element(name.uri, name.local).is_none() {
            return Err((XQDY0084, "missing global element declaration".into()));
        }
        let explicit = if let Mode::Type(id) = self {
            Some(id)
        } else {
            None
        };
        if explicit.is_some()
            && explicit == registry.type_id(XS, "untypedAtomic")
            && std::iter::successors(table.first_child(root), |&p| table.next_sibling(p))
                .any(|p| matches!(table.records()[p].kind(), NodeKind::Element(_)))
        {
            return Err((
                XPTY0004,
                "xs:untypedAtomic does not allow element children".into(),
            ));
        }
        let validate = |doc: &Document| {
            registry
                .validate_as(doc, explicit, self == Mode::Lax)
                .map(|a| a.validated.unwrap())
                .map_err(|e| (XQDY0027, e.to_string()))
        };
        let types = validate(doc)?;
        if !types.defaults.is_empty() {
            let mut b = crate::DocumentBuilder::fragment();
            let fail = |_| (XQDY0027, "cannot apply schema defaults".into());
            construct::copy_with_defaults(&mut b, doc, 0, CopyNamespaces::default(), Some(&types))
                .map_err(fail)?;
            let updated = b.finish().map_err(fail)?;
            let types = validate(&updated)?;
            return Ok(Node::generated(updated, node.pre())
                .with_base(node.base().map(Arc::from))
                .with_types(types));
        }
        Ok(node.with_types(types))
    }
}
