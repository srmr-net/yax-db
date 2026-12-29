//! XPath step and path expression parsing.
use super::{Axis, Error, Expr, Kind, Language, Parser, Start, Step, Test, ncname, precedence};
use crate::query::ErrorCode::{XPST0003, XQST0134};

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn path(&mut self, start: Start) -> Result<Kind, Error> {
        use Axis::{
            Ancestor, AncestorOrSelf, Attribute, Child, Descendant, DescendantOrSelf, Following,
            FollowingSibling, Parent, Preceding, PrecedingSibling, SelfNode,
        };
        let mut steps = vec![];
        loop {
            let deep = self.take("//");
            if !deep
                && self.take("/")
                && steps.is_empty()
                && matches!(start, Start::Root)
                && (matches!(self.peek(), "" | ")" | "," | "]" | "}" | "}`" | ";")
                    || precedence(self.peek()) > 0
                        && self.peek() != "*"
                        // Only XQuery can start a constructor step with '<'.
                        && !(self.language == Language::XQuery && self.peek() == "<")
                        && !ncname(self.peek()))
            {
                break;
            }
            if self.peek() == "<" && !self.constructors.contains_key(&self.tokens[self.pos].start) {
                return Err(self.coded(XPST0003, "expected path step"));
            }
            if matches!(self.peek(), "$" | "?" | "(" | "[")
                || self.next_is("#")
                || matches!(self.peek(), "map" | "array") && self.next_is("{")
                || self.language == Language::XQuery
                    && (matches!(self.peek(), "``[" | "%")
                        || matches!(self.peek(), "ordered" | "unordered") && self.next_is("{")
                        || self.constructors.contains_key(&self.tokens[self.pos].start)
                        || self.starts_computed_constructor(self.peek()))
                || self
                    .peek()
                    .starts_with(|c: char| c.is_ascii_digit() || matches!(c, '\'' | '"'))
                || self.function_call()
                    && self
                        .peek()
                        .starts_with(|c: char| c.is_alphabetic() || c == '_')
            {
                if deep {
                    steps.push(Step::descendant_any())
                }
                let offset = self.tokens[self.pos].start;
                let left = Expr {
                    kind: Kind::Path(start, steps),
                    offset,
                };
                let right = self.postfix()?;
                return Ok(Kind::ComputedStep {
                    input: Box::new(left),
                    step: Box::new(right),
                    intermediate: matches!(self.peek(), "/" | "//"),
                });
            }
            let (axis, test) = if self.take("..") {
                (Parent, Test::Any)
            } else if self.take(".") {
                (SelfNode, Test::Any)
            } else {
                let axis = if self.take("@") {
                    Attribute
                } else if self.next_is("::") {
                    let axis = match self.peek() {
                        "child" => Child,
                        "attribute" => Attribute,
                        "parent" => Parent,
                        "self" => SelfNode,
                        "ancestor" => Ancestor,
                        "ancestor-or-self" => AncestorOrSelf,
                        "descendant" => Descendant,
                        "descendant-or-self" => DescendantOrSelf,
                        "preceding" => Preceding,
                        "following" => Following,
                        "preceding-sibling" => PrecedingSibling,
                        "following-sibling" => FollowingSibling,
                        "namespace" if self.language == Language::XPath => {
                            return Err(self.error("unsupported namespace axis"));
                        }
                        _ => return Err(self.coded(XPST0003, "unknown axis")),
                    };
                    self.pos += 2;
                    axis
                } else if matches!(self.peek(), "attribute" | "schema-attribute")
                    && self.next_is("(")
                {
                    Attribute
                } else if self.language == Language::XQuery
                    && self.peek() == "namespace-node"
                    && self.next_is("(")
                {
                    return Err(self.coded(
                        XQST0134,
                        "namespace-node() requires an explicit axis in XQuery",
                    ));
                } else {
                    Child
                };
                (axis, self.test(axis == Attribute)?)
            };
            steps.push(Step {
                deep,
                axis,
                test,
                predicates: self.predicates()?,
            });
            if !matches!(self.peek(), "/" | "//") {
                break;
            }
        }
        Ok(Kind::Path(start, steps))
    }
}
