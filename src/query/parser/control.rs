//! XQuery ExprSingle alternatives with clause-local variable scopes.
use super::{Arc, Error, Expr, Kind, MAX_PARSE_DEPTH, Parser, QName, Test, types};
use crate::query::ErrorCode::XPST0003;

#[derive(Debug, Clone)]
pub(in crate::query) enum Control {
    Switch(Expr, Vec<(Vec<Expr>, Expr)>, Expr),
    Typeswitch(Expr, Vec<TypeCase>, TypeCase),
    Try(Expr, Vec<(Vec<Test>, Expr)>),
}

#[derive(Debug, Clone)]
pub(in crate::query) struct TypeCase {
    pub types: Vec<types::SequenceType>,
    pub variable: Option<QName>,
    pub body: Expr,
}

pub(in crate::query) const ERROR_FIELDS: [&str; 7] = [
    "code",
    "description",
    "value",
    "module",
    "line-number",
    "column-number",
    "additional",
];

pub(in crate::query) fn error_name(local: &str) -> QName {
    QName {
        uri: "http://www.w3.org/2005/xqt-errors".into(),
        local: local.into(),
    }
}

impl Parser<'_, '_> {
    fn clause(&mut self, keyword: &str) -> Result<(), Error> {
        if self.take(keyword) {
            Ok(())
        } else {
            Err(self.coded(XPST0003, &format!("expected {keyword}")))
        }
    }

    pub(super) fn control(&mut self) -> Result<Expr, Error> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err(self.error("expression nesting limit exceeded"));
        }
        self.depth += 1;
        let offset = self.tokens[self.pos].start;
        let keyword = self.peek();
        self.pos += 1;
        let control = if keyword == "try" {
            let body = self.enclosed()?;
            let mut handlers = vec![];
            while self.take("catch") {
                let mut names = vec![];
                loop {
                    if self.next_is("(") {
                        return Err(self.coded(XPST0003, "expected catch name test"));
                    }
                    names.push(self.test(true)?);
                    if !self.take("|") {
                        break;
                    }
                }
                let outer = self.scope.len();
                self.scope.extend(ERROR_FIELDS.map(error_name));
                let handler = self.enclosed()?;
                self.scope.truncate(outer);
                handlers.push((names, handler));
            }
            if handlers.is_empty() {
                return Err(self.coded(XPST0003, "expected catch clause"));
            }
            Control::Try(body, handlers)
        } else {
            self.clause("(")?;
            let operand = self.sequence()?;
            self.clause(")")?;
            if self.peek() != "case" {
                return Err(self.coded(XPST0003, "expected case clause"));
            }
            if keyword == "switch" {
                let mut cases = vec![];
                while self.peek() == "case" {
                    let mut keys = vec![];
                    while self.take("case") {
                        keys.push(self.single()?);
                    }
                    self.clause("return")?;
                    cases.push((keys, self.single()?));
                }
                self.clause("default")?;
                self.clause("return")?;
                Control::Switch(operand, cases, self.single()?)
            } else {
                let mut cases = vec![];
                while self.take("case") {
                    cases.push(self.type_case(false)?);
                }
                self.clause("default")?;
                Control::Typeswitch(operand, cases, self.type_case(true)?)
            }
        };
        self.depth -= 1;
        Ok(Expr {
            offset,
            kind: Kind::Control(Arc::new(control)),
        })
    }

    fn type_case(&mut self, default: bool) -> Result<TypeCase, Error> {
        let variable = self.take("$").then(|| self.name("")).transpose()?;
        let mut types = vec![];
        if !default {
            if variable.is_some() {
                self.clause("as")?;
            }
            types.push(self.sequence_type()?);
            while self.take("|") {
                types.push(self.sequence_type()?);
            }
        }
        self.clause("return")?;
        let outer = self.scope.len();
        self.scope.extend(variable.iter().cloned());
        let body = self.single()?;
        self.scope.truncate(outer);
        Ok(TypeCase {
            types,
            variable,
            body,
        })
    }
}
