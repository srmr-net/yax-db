//! XQuery Update Facility expressions and copy/modify/return transforms.
use super::{
    Arc, Error, Expr, Kind, MAX_PARSE_DEPTH, MODIFY_LOOKAHEAD, Parser, Start, Transform, ncname,
    precedence, update,
};
use crate::query::ErrorCode::XPST0003;

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn update_expr(&mut self) -> Result<Expr, Error> {
        use update::{Placement, Primitive};
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.updates.insert(offset);
        let keyword = self.peek();
        self.pos += 1;
        let value = keyword == "replace" && self.take("value");
        if value {
            self.require("of")?;
        }
        if !matches!(keyword, "delete" | "insert") || !self.take("nodes") {
            self.require("node")?;
        }
        let first = self.single()?;
        let primitive = match keyword {
            "delete" => Primitive::Delete(first),
            "rename" => {
                self.require("as")?;
                Primitive::Rename(first, self.single()?)
            }
            "replace" => {
                self.require("with")?;
                Primitive::Replace(first, self.single()?, value)
            }
            _ => {
                let placement = if self.take("before") {
                    Placement::Before
                } else if self.take("after") {
                    Placement::After
                } else {
                    let placement = if self.take("as") {
                        if self.take("first") {
                            Placement::First
                        } else {
                            self.require("last")?;
                            Placement::Last
                        }
                    } else {
                        Placement::Into
                    };
                    self.require("into")?;
                    placement
                };
                Primitive::Insert(first, placement, self.single()?)
            }
        };
        self.depth -= 1;
        Ok(Expr {
            offset,
            kind: Kind::Update(offset, Arc::new(primitive)),
        })
    }
    pub(super) fn transform(&mut self) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.pos += 1;
        let outer = self.scope.len();
        let mut bindings = vec![];
        loop {
            self.require("$")?;
            let name = self.name("")?;
            self.require(":=")?;
            // A bare document root can be followed directly by the clause
            // delimiter. Keep /modify and /modify/... usable as paths.
            let source = if self.peek() == "/"
                && self.next_is("modify")
                && self.tokens.get(self.pos + 2).is_some_and(|t| {
                    t.text == "("
                        || (ncname(t.text) && t.text != "modify" && precedence(t.text) == 0)
                        || self
                            .tokens
                            .get(self.pos + MODIFY_LOOKAHEAD)
                            .is_some_and(|next| {
                            next.text == "("
                                && t.text != "modify"
                                && (t.text.contains(':') || t.text.starts_with("Q{"))
                        })
                }) {
                self.pos += 1;
                Expr {
                    offset: self.tokens[self.pos - 1].start,
                    kind: Kind::Path(Start::Root, vec![]),
                }
            } else {
                self.single()?
            };
            self.scope.push(name.clone());
            bindings.push((Some(name), source));
            if !self.take(",") {
                break;
            }
        }
        self.require("modify")?;
        let modify = self.single()?;
        self.require("return")?;
        let result = self.single()?;
        self.scope.truncate(outer);
        self.depth -= 1;
        Ok(self.register_transform(
            offset,
            Transform {
                bindings,
                modify,
                result,
            },
        ))
    }

    pub(super) fn register_transform(&mut self, offset: usize, transform: Transform) -> Expr {
        let transform = Arc::new(transform);
        self.transforms.push(transform.clone());
        Expr {
            offset,
            kind: Kind::Transform(transform),
        }
    }

    pub(super) fn transform_with(&mut self, source: Expr, offset: usize) -> Result<Expr, Error> {
        self.require("with")?;
        let modify = self.enclosed()?;
        let result = Expr {
            offset,
            kind: Kind::Context,
        };
        Ok(self.register_transform(
            offset,
            Transform {
                bindings: vec![(None, source)],
                modify,
                result,
            },
        ))
    }
    pub(super) fn updating_invoke(&mut self) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        self.pos += 2;
        let start = self.tokens[self.pos].start;
        let call = self.postfix()?;
        self.depth -= 1;
        // A named call is itself a primary expression. Require a separate
        // argument list for the dynamic invocation, e.g. local:make()($n).
        if call.offset == start {
            return Err(self.coded(XPST0003, "expected dynamic argument list"));
        }
        let Kind::Invoke(target, args) = call.kind else {
            return Err(self.coded(XPST0003, "expected a dynamic call after invoke updating"));
        };
        if args.iter().any(Option::is_none) {
            return Err(self.coded(XPST0003, "updating invocation cannot contain placeholders"));
        }
        self.updates.insert(offset);
        Ok(Expr {
            offset,
            kind: Kind::UpdatingInvoke(offset, target, args),
        })
    }
}
