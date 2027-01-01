//! Prolog variable, function, option, and context-item declarations,
//! plus function annotations and reserved-name checks.
use super::{
    ARRAY_NS, AnnotationSite, ContextItem, Declarations, Error, Expr, FN, Kind, Language, MAP_NS,
    MATH_NS, MAX_MODULE_BINDINGS, Parser, PendingFunction, QName, XS, functions, types,
};
use crate::query::ErrorCode::{
    XPST0003, XPST0008, XPST0017, XQST0034, XQST0045, XQST0048, XQST0049, XQST0060, XQST0099,
    XQST0106, XQST0108, XQST0109, XQST0110, XQST0113, XQST0116, XQST0123, XUST0032, XUST0033,
    XUST0034,
};

pub(super) fn reserved_function_name(s: &str) -> bool {
    matches!(
        s,
        "array"
            | "attribute"
            | "comment"
            | "document-node"
            | "element"
            | "empty-sequence"
            | "function"
            | "if"
            | "item"
            | "map"
            | "namespace-node"
            | "node"
            | "processing-instruction"
            | "schema-attribute"
            | "schema-element"
            | "switch"
            | "text"
            | "typeswitch"
    )
}

pub(super) fn user_namespace(name: &QName) -> bool {
    !matches!(
        name.uri.as_str(),
        FN | XS
            | MAP_NS
            | ARRAY_NS
            | MATH_NS
            | "http://www.w3.org/XML/1998/namespace"
            | "http://www.w3.org/2001/XMLSchema-instance"
    )
}


impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn parse_prolog_declarations(
        &mut self,
        target: Option<&str>,
        module_uri: Option<&str>,
        declarations: &mut Declarations,
        bindings: &mut Vec<(QName, Expr)>,
    ) -> Result<(), Error> {
        while self.peek() == "declare"
            && (self.next_is("context")
                || self.next_is("variable")
                || self.next_is("function")
                || self.next_is("updating")
                || self.next_is("option")
                || self.next_is("%"))
        {
            if self.next_is("context") {
                self.parse_context_item_decl(target, declarations)?;
            } else if self.next_is("option") {
                self.parse_option_decl(target, declarations)?;
            } else {
                self.pos += 1;
                let (visibility, category) = self.annotations(AnnotationSite::Declaration)?;
                let private = visibility.unwrap_or(false);
                if self.take("function") {
                    self.parse_function_decl(module_uri, private, category, declarations)?;
                } else {
                    self.parse_variable_decl(module_uri, private, declarations, bindings)?;
                }
            }
        }
        Ok(())
    }

    fn parse_context_item_decl(
        &mut self,
        target: Option<&str>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        if declarations.context_item.is_some() {
            return Err(self.coded(XQST0099, "duplicate context item declaration"));
        }
        let offset = self.tokens[self.pos].start;
        self.pos += 2;
        self.require("item")?;
        let item = if self.take("as") {
            self.item_type()?
        } else {
            types::ItemType::Any
        };
        let external = self.take("external");
        let initializer = if self.take(":=") {
            Some(self.single()?)
        } else if external {
            None
        } else {
            return Err(self.coded(XPST0003, "expected context item initializer"));
        };
        if target.is_some() && initializer.is_some() {
            return Err(self.coded(
                XQST0113,
                "library context item must be external without a default",
            ));
        }
        self.require(";")?;
        declarations.context_item = Some(ContextItem {
            offset,
            external,
            initializer,
            required: types::SequenceType::Items(item, types::Occurrence::One),
        });
        Ok(())
    }

    fn parse_option_decl(
        &mut self,
        target: Option<&str>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        self.pos += 2;
        let option = self.name("http://www.w3.org/2012/xquery")?;
        let literal = self.peek();
        if !literal.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected output option string"));
        }
        let value = self.string_literal(literal)?;
        if option.uri != "http://www.w3.org/2010/xslt-xquery-serialization" {
            if option.uri == "http://www.w3.org/2012/xquery" {
                return Err(self.coded(XQST0123, "unknown standard option"));
            }
            // Implementation-specific options from other processors are ignored.
            return self.require(";");
        }
        if target.is_some() {
            return Err(self.coded(XQST0108, "output options require a main module"));
        }
        if !functions::output_option(&option.local) {
            return Err(self.coded(XQST0109, "unknown output option"));
        }
        if declarations.output.insert(option.local, value).is_some() {
            return Err(self.coded(XQST0110, "duplicate output option"));
        }
        self.require(";")
    }

    fn parse_function_decl(
        &mut self,
        module_uri: Option<&str>,
        private: bool,
        category: Option<types::Category>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        let offset = self.tokens[self.pos].start;
        if reserved_function_name(self.peek()) {
            return Err(self.coded(XPST0003, "reserved function name"));
        }
        let name = self.name(&self.context.function_namespace)?;
        if !self.take("(") {
            return Err(self.coded(XPST0003, "expected function parameter list"));
        }
        if name.uri.is_empty() {
            return Err(Error::new(
                self.source,
                offset,
                XQST0060,
                "function requires a namespace",
            ));
        }
        if !user_namespace(&name) {
            return Err(Error::new(
                self.source,
                offset,
                XQST0045,
                "reserved function namespace",
            ));
        }
        if module_uri.as_deref().is_some_and(|ns| ns != name.uri) {
            return Err(self.coded(XQST0048, "function outside library namespace"));
        }
        let definition = self.function_body(Some(category == Some(types::Category::Required)))?;
        if private {
            declarations
                .private_functions
                .insert((name.clone(), definition.params.len()));
        }
        self.require(";")?;
        if definition.params.len() == 1 && self.context.schemas.constructor(&name)
            || declarations
                .functions
                .insert((name, definition.params.len()), definition)
                .is_some()
        {
            return Err(Error::new(
                self.source,
                offset,
                XQST0034,
                "duplicate function name and arity",
            ));
        }
        Ok(())
    }

    fn parse_variable_decl(
        &mut self,
        module_uri: Option<&str>,
        private: bool,
        declarations: &mut Declarations,
        bindings: &mut Vec<(QName, Expr)>,
    ) -> Result<(), Error> {
        if bindings.len() >= MAX_MODULE_BINDINGS {
            return Err(self.error("variable declaration limit exceeded"));
        }
        if !self.take("variable") {
            return Err(self.coded(XPST0003, "expected function or variable"));
        }
        self.require("$")?;
        let name = self.name("")?;
        if module_uri.as_deref().is_some_and(|ns| ns != name.uri) {
            return Err(self.coded(XQST0048, "variable outside library namespace"));
        }
        if private {
            declarations.private_variables.insert(name.clone());
        }
        if self.scope.contains(&name) {
            return Err(self.coded(XQST0049, "duplicate variable declaration"));
        }
        let required = self.annotation()?;
        let external = self.take("external");
        if external {
            declarations.external_names.insert(name.clone());
        }
        let initialized = self.take(":=");
        let mut value = if initialized {
            let before = self.externals.len();
            let init = self.single()?;
            if let Some((_, offset)) = self.externals[before..].iter().find(|(n, _)| n == &name) {
                return Err(Error::new(
                    self.source,
                    *offset,
                    XPST0008,
                    "variable outside its own scope",
                ));
            }
            init
        } else if external {
            let offset = self.tokens[self.pos].start;
            declarations.required_externals.push((name.clone(), offset));
            Expr {
                offset,
                kind: Kind::Variable(name.clone()),
            }
        } else {
            return Err(self.coded(XPST0003, "expected initialized variable declaration"));
        };
        if external && initialized {
            value = Expr {
                offset: value.offset,
                kind: Kind::ExternalDefault(name.clone(), Box::new(value)),
            };
        }
        if let Some(target) = required {
            value = Expr {
                offset: value.offset,
                kind: Kind::Type(types::Operator::Declared(target), Box::new(value)),
            };
        }
        self.require(";")?;
        self.scope.push(name.clone());
        bindings.push((name, value));
        Ok(())
    }
    pub(super) fn validate_function(
        &mut self,
        name: &QName,
        arity: usize,
        start: usize,
        direct: bool,
    ) -> Result<(), Error> {
        if self.context.stylesheet_functions.contains(&(name.clone(), arity))
        {
            return Ok(());
        }
        if self.context.xslt && name.uri == FN
            && ((name.local == "current-merge-group" && arity <= 1)
                || (name.local == "current-merge-key" && arity == 0))
        {
            if self.context.xslt_pattern {
                let code = if name.local == "current-merge-group" {
                    crate::query::ErrorCode::XTSE3470
                } else {
                    crate::query::ErrorCode::XTSE3500
                };
                return Err(self.coded(code, "merge function in pattern"));
            }
            return Ok(());
        }
        if self.context.xslt && name.uri == FN && matches!(name.local.as_str(), "regex-group" | "accumulator-before" | "accumulator-after") && arity == 1 {
            return Ok(());
        }
        if self.context.xslt && name.uri == FN && name.local == "key" && matches!(arity, 2 | 3) {
            return Ok(());
        }
        if self.context.xslt && name.uri == FN && name.local == "snapshot" && arity <= 1 {
            return Err(Error::new(self.source, start, crate::query::ErrorCode::Unsupported, "XSLT snapshot()"));
        }
        let put = name.uri == FN && name.local == "put";
        if put && (self.language != Language::XQuery || !matches!(arity, 2 | 3)) {
            return Err(Error::new(
                self.source,
                start,
                XPST0017,
                "unknown function or arity",
            ));
        }
        if arity == 1 && self.context.schemas.constructor(name) {
            return Ok(());
        }
        if self.language == Language::XQuery && (user_namespace(name) || put && direct) {
            self.pending.push(PendingFunction {
                key: (name.clone(), arity),
                offset: start,
                direct,
            });
            return Ok(());
        }
        match functions::signatures::available(name, arity) {
            Some(true) => Ok(()),
            Some(false) | None => Err(Error::new(
                self.source,
                start,
                XPST0017,
                "unknown function or arity",
            )),
        }
    }

    pub(super) fn annotation(&mut self) -> Result<Option<types::SequenceType>, Error> {
        if self.take("as") {
            Ok(Some(self.sequence_type()?))
        } else {
            Ok(None)
        }
    }

    pub(super) fn annotations(
        &mut self,
        site: AnnotationSite,
    ) -> Result<(Option<bool>, Option<types::Category>), Error> {
        use types::Category::{Allowed, Required, Simple};
        const XQ: &str = "http://www.w3.org/2012/xquery";
        let mut visibility = None;
        let mut category = None;
        let mut duplicate = false;
        // XQUF compatibility syntax allows bare "updating" anywhere in
        // a declaration's annotation list. Inline functions and tests need %.
        while self.take("%") || (site == AnnotationSite::Declaration && self.peek() == "updating") {
            let name = self.name(XQ)?;
            if name.uri == XQ && matches!(name.local.as_str(), "private" | "public") {
                duplicate |= visibility.replace(name.local == "private").is_some();
            } else if name.uri == XQ && matches!(name.local.as_str(), "updating" | "simple") {
                if category.is_some() {
                    return Err(self.coded(
                        if site == AnnotationSite::Test {
                            XUST0034
                        } else {
                            XUST0033
                        },
                        "duplicate function category annotation",
                    ));
                }
                let assertion = if name.local == "simple" {
                    Simple
                } else if site != AnnotationSite::Test {
                    Required
                } else if self.take("(") {
                    let literal = self.peek();
                    if !literal.starts_with(['\'', '"']) {
                        return Err(self.coded(XPST0003, "expected update assertion string"));
                    }
                    let value = self.string_literal(literal)?;
                    self.require(")")?;
                    match value.as_str() {
                        "required" => Required,
                        "allowed" => Allowed,
                        "prohibited" => Simple,
                        _ => return Err(self.coded(XPST0003, "invalid update assertion")),
                    }
                } else {
                    Allowed
                };
                category = Some(assertion);
                if self.peek() == "(" {
                    return Err(self.coded(XPST0003, "unexpected annotation arguments"));
                }
            } else if !user_namespace(&name) || name.uri == XQ {
                return Err(self.coded(XQST0045, "reserved annotation namespace"));
            }
            // Unknown extension annotations have no implementation-defined behavior.
            if self.take("(") {
                loop {
                    let literal = self.peek();
                    if literal.starts_with(['\'', '"']) {
                        self.string_literal(literal)?;
                    } else if literal.starts_with(|c: char| c.is_ascii_digit())
                        || literal
                            .strip_prefix('.')
                            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
                    {
                        self.pos += 1;
                    } else {
                        return Err(self.coded(XPST0003, "expected an annotation literal"));
                    }
                    if !self.take(",") {
                        break;
                    }
                }
                if !self.take(")") {
                    return Err(self.coded(XPST0003, "expected literal annotation arguments"));
                }
            }
        }
        if duplicate && site == AnnotationSite::Declaration {
            return Err(self.coded(
                if self.peek() == "variable" {
                    XQST0116
                } else {
                    XQST0106
                },
                "duplicate visibility annotation",
            ));
        }
        if category.is_some() && self.peek() == "variable" {
            return Err(self.coded(XUST0032, "function category annotation on a variable"));
        }
        Ok((visibility, category))
    }

}
