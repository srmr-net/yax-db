//! SequenceType, ItemType, KindTest, NameTest, and type operator parsing.
use super::{
    AnnotationSite, Arc, Error, Language, MAX_PARSE_DEPTH, Parser, Test, TypeUse, XS, ncname,
    schema, types,
};
use crate::query::ErrorCode::{
    XPST0003, XPST0008, XPST0051, XPST0080, XPST0081, XPTY0004, XQST0052,
};

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn schema_name(&mut self, usage: TypeUse) -> Result<String, Error> {
        let offset = self.tokens[self.pos].start;
        let default = self.context.namespaces.get("").map_or("", String::as_str);
        let name = self.name(default)?;
        let local = name.local.as_str();
        if usage == TypeUse::Cast
            && name.uri == XS
            && matches!(local, "anyAtomicType" | "anySimpleType" | "NOTATION")
        {
            return Err(Error::new(
                self.source,
                offset,
                XPST0080,
                "abstract cast target",
            ));
        }
        let known = if usage == TypeUse::Annotation {
            schema::known(local)
                || matches!(
                    local,
                    "anyAtomicType" | "anySimpleType" | "anyType" | "untyped" | "NOTATION"
                )
        } else if usage == TypeUse::Cast {
            schema::known(local)
        } else {
            matches!(local, "anyAtomicType" | "NOTATION")
                || schema::known(local) && !matches!(local, "NMTOKENS" | "IDREFS" | "ENTITIES")
        };
        if name.uri != XS
            && let Some(id) = self.context.schemas.type_id(&name.uri, local)
            && (usage == TypeUse::Annotation
                || self.context.schemas.definition(id).is_some_and(|d| !d.complex))
        {
            return Ok(crate::schema::type_key(&name));
        }
        if name.uri != XS || !known {
            let code = if usage == TypeUse::Annotation {
                XPST0008
            } else if usage == TypeUse::Cast && self.language == Language::XQuery {
                XQST0052
            } else {
                XPST0051
            };
            return Err(Error::new(
                self.source,
                offset,
                code,
                "unknown or invalid type name",
            ));
        }
        Ok(name.local)
    }

    pub(super) fn type_operator(&mut self, op: &str) -> Result<types::Operator, Error> {
        use types::Operator;
        let keyword = if op == "instance" { "of" } else { "as" };
        if !self.take(keyword) {
            return Err(self.coded(XPST0003, "expected type operator keyword"));
        }
        if matches!(op, "cast" | "castable") {
            if self.next_is("(") || self.peek() == "(" {
                return Err(self.coded(XPST0003, "expected a single type name"));
            }
            let target = self.schema_name(TypeUse::Cast)?;
            return Ok(Operator::Cast {
                target,
                optional: self.take("?"),
                test: op == "castable",
            });
        }
        let target = self.sequence_type()?;
        Ok(if op == "instance" {
            Operator::Instance(target)
        } else {
            Operator::Treat(target)
        })
    }

    pub(super) fn atomic_item_type(&mut self) -> Result<types::ItemType, Error> {
        use types::ItemType;
        let key = self.schema_name(TypeUse::Item)?;
        Ok(if let Some(id) = self.context.schemas.by_key(&key) {
            let mut members = vec![];
            if !self.context.schemas.atomic_members(id, &mut members) {
                return Err(self.coded(XPST0051, "expected an atomic or pure union type"));
            }
            ItemType::Schema(key, members, self.context.schemas.clone())
        } else {
            ItemType::Atomic(key)
        })
    }
    pub(super) fn sequence_type(&mut self) -> Result<types::SequenceType, Error> {
        use types::{Occurrence, SequenceType};
        let target = if self.peek() == "empty-sequence" && self.next_is("(") {
            self.pos += 2;
            self.require(")")?;
            if self.peek() == "?" {
                return Err(self.coded(
                    XPST0003,
                    "empty-sequence cannot have an occurrence indicator",
                ));
            }
            SequenceType::Empty
        } else {
            let item = self.item_type()?;
            let occurrence = if self.take("?") {
                Occurrence::Optional
            } else if self.take("*") {
                Occurrence::Many
            } else if self.take("+") {
                Occurrence::NonEmpty
            } else {
                Occurrence::One
            };
            SequenceType::Items(item, occurrence)
        };
        Ok(target)
    }

    pub(super) fn function_test(&mut self, category: types::Category) -> Result<types::ItemType, Error> {
        self.pos += 2;
        if self.take("*") {
            if !self.take(")") {
                return Err(self.coded(XPST0003, "expected ) after function wildcard"));
            }
            return Ok(types::ItemType::Function(category));
        }
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("function type nesting limit exceeded"));
        }
        self.depth += 1;
        let mut params = Vec::new();
        if !self.take(")") {
            loop {
                params.push(self.sequence_type()?);
                if !self.take(",") {
                    break;
                }
            }
            if !self.take(")") {
                return Err(self.coded(XPST0003, "expected ) after function parameter types"));
            }
        }
        if !self.take("as") {
            return Err(self.coded(XPST0003, "expected function return type"));
        }
        let result = self.sequence_type()?;
        self.depth -= 1;
        Ok(types::ItemType::Typed(Arc::new(types::Signature {
            category,
            params,
            result,
        })))
    }

    pub(super) fn item_type(&mut self) -> Result<types::ItemType, Error> {
        use types::ItemType;
        let mut parens = 0;
        while self.take("(") {
            parens += 1;
            if parens + self.depth > MAX_PARSE_DEPTH {
                return Err(self.error("type nesting limit exceeded"));
            }
        }
        let mut category = types::Category::Simple;
        if self.language == Language::XQuery && self.peek() == "%" {
            category = self
                .annotations(AnnotationSite::Test)?
                .1
                .unwrap_or_default();
            if self.peek() != "function" {
                return Err(self.coded(XPST0003, "expected annotated function test"));
            }
        }
        let item = if !self.next_is("(") {
            self.atomic_item_type()?
        } else {
            match self.peek() {
                "item" => {
                    self.pos += 2;
                    self.require(")")?;
                    ItemType::Any
                }
                "function" => self.function_test(category)?,
                kind @ ("map" | "array") => {
                    self.pos += 2;
                    let test = if self.take("*") {
                        if kind == "map" {
                            ItemType::Map
                        } else {
                            ItemType::Array
                        }
                    } else {
                        if self.depth >= MAX_PARSE_DEPTH {
                            return Err(self.error("collection type nesting limit exceeded"));
                        }
                        self.depth += 1;
                        let t = if kind == "map" {
                            let key = self.atomic_item_type()?;
                            if !self.take(",") {
                                return Err(
                                    self.coded(XPST0003, "expected , after atomic map key type")
                                );
                            }
                            ItemType::MapOf(Box::new(key), Box::new(self.sequence_type()?))
                        } else {
                            ItemType::ArrayOf(Box::new(self.sequence_type()?))
                        };
                        self.depth -= 1;
                        t
                    };
                    self.require(")")?;
                    test
                }
                "empty-sequence" => {
                    return Err(self.coded(XPST0003, "empty-sequence is not an item type"));
                }
                "element"
                | "attribute"
                | "document-node"
                | "node"
                | "text"
                | "comment"
                | "namespace-node"
                | "schema-element"
                | "schema-attribute"
                | "processing-instruction" => {
                    ItemType::Node(Box::new(self.test(false)?), self.context.schemas.clone())
                }
                _ => return Err(self.coded(XPST0003, "invalid item type")),
            }
        };
        for _ in 0..parens {
            self.require(")")?
        }
        Ok(item)
    }
    pub(super) fn test(&mut self, attribute: bool) -> Result<Test, Error> {
        let token = self.peek();
        if self.next_is("(") {
            self.pos += 2;
            let test = match token {
                "node" => Test::Any,
                "namespace-node" => Test::Namespace,
                "text" => Test::Text,
                "comment" => Test::Comment,
                "element" | "attribute" => {
                    let default = if token == "attribute" {
                        ""
                    } else {
                        self.context.namespaces.get("").map_or("", String::as_str)
                    };
                    let name = if self.peek() == ")" || self.take("*") {
                        None
                    } else {
                        Some(self.name(default)?)
                    };
                    let annotation = if self.take(",") {
                        let name = self.schema_name(TypeUse::Annotation)?;
                        Some(name)
                    } else {
                        None
                    };
                    if token == "element" {
                        let nillable = annotation.is_none() || self.take("?");
                        Test::Element(name, annotation, nillable)
                    } else {
                        Test::Attribute(name, annotation)
                    }
                }
                "schema-element" | "schema-attribute" => {
                    if self.peek().starts_with('*') || self.peek().ends_with(":*") {
                        return Err(self.coded(XPST0003, "schema test requires a QName"));
                    }
                    let default = self.context.namespaces.get("").map_or("", String::as_str);
                    let q = self.name(default)?;
                    let attr = token == "schema-attribute";
                    let r = &self.context.schemas;
                    let d = if attr {
                        r.attribute(&q.uri, &q.local)
                    } else {
                        r.element(&q.uri, &q.local)
                    }
                    .ok_or_else(|| self.coded(XPST0008, "unknown schema declaration"))?;
                    let ty = Some(r.annotation_key(d.type_id));
                    if attr {
                        Test::Attribute(Some(q), ty)
                    } else {
                        let mut choices = vec![Test::Element(Some(q.clone()), ty, d.nillable)];
                        for member in r.substitutions.keys().filter(|m| r.substitutes(m, &q)) {
                            let Some(dec) = r.element(&member.uri, &member.local) else {
                                continue;
                            };
                            let mut members = vec![];
                            if r.atomic_members(dec.type_id, &mut members) && members.len() > 1 {
                                choices.extend(members.into_iter().map(|ty| {
                                    Test::Element(Some(member.clone()), Some(ty), dec.nillable)
                                }));
                            }
                            choices.push(Test::Element(
                                Some(member.clone()),
                                Some(r.annotation_key(dec.type_id)),
                                dec.nillable,
                            ));
                        }
                        if choices.len() == 1
                            && let Some(single) = choices.pop()
                        {
                            single
                        } else {
                            Test::Alternatives(choices)
                        }
                    }
                }
                "document-node" => {
                    let child = if matches!(self.peek(), "element" | "schema-element")
                        && self.next_is("(")
                    {
                        Some(Box::new(self.test(false)?))
                    } else {
                        None
                    };
                    Test::Document(child)
                }
                "processing-instruction" => {
                    let target = if self.peek() == ")" {
                        None
                    } else {
                        let token = self.peek();
                        let offset = self.tokens[self.pos].start;
                        let target = if token.starts_with(['\'', '"']) {
                            self.string_literal(token)?
                                .trim_matches([' ', '\t', '\r', '\n'])
                                .to_owned()
                        } else {
                            if !ncname(token) {
                                return Err(
                                    self.coded(XPST0003, "expected processing instruction target")
                                );
                            }
                            self.pos += 1;
                            token.to_owned()
                        };
                        if !ncname(&target) {
                            return Err(Error::new(
                                self.source,
                                offset,
                                XPTY0004,
                                "instruction target must be an NCName",
                            ));
                        }
                        Some(target)
                    };
                    Test::Pi(target)
                }
                _ => return Err(self.coded(XPST0003, "invalid node test")),
            };
            self.require(")")?;
            return Ok(test);
        }
        if self.take("*") {
            return Ok(Test::Wildcard {
                uri: None,
                local: None,
            });
        }
        if let Some(uri) = token.strip_prefix("Q{").and_then(|s| s.strip_suffix("}*")) {
            let uri = self.expanded_uri(uri)?;
            self.pos += 1;
            return Ok(Test::Wildcard {
                uri: Some(uri),
                local: None,
            });
        }
        if let Some(local) = token.strip_prefix("*:") {
            self.pos += 1;
            return Ok(Test::Wildcard {
                uri: None,
                local: Some(local.into()),
            });
        }
        if let Some(prefix) = token.strip_suffix(":*") {
            let uri = self
                .context
                .namespaces
                .get(prefix)
                .ok_or_else(|| self.coded(XPST0081, "unknown namespace prefix"))?;
            self.pos += 1;
            return Ok(Test::Wildcard {
                uri: Some(uri.clone()),
                local: None,
            });
        }
        let default = if attribute {
            ""
        } else {
            self.context.namespaces.get("").map_or("", String::as_str)
        };
        Ok(Test::Name(self.name(default)?))
    }
}
