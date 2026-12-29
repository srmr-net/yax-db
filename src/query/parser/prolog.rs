//! XQuery module prolog, version header, setter declarations, and top-level
//! `parse` entry point.
use super::{
    Collation, CopyNamespaces, DEFAULT_DECL_TOKENS, Declarations, Error, Expr, Externals, Kind,
    Language, Parser, StaticContext, functions, update,
};
use crate::query::ErrorCode::{
    FONS0005, XPST0001, XPST0003, XQST0031, XQST0032, XQST0038, XQST0046, XQST0055, XQST0059,
    XQST0065, XQST0066, XQST0067, XQST0068, XQST0069, XQST0070, XQST0087, XUST0003,
};
use std::collections::HashSet;

pub(super) type DecimalFormatSpec<'a> = (usize, Option<String>, Vec<(&'a str, String)>);

#[derive(Default)]
pub(super) struct PrologState<'a> {
    pub seen_function_namespace: bool,
    pub seen_base: bool,
    pub missing_schema: Option<Error>,
    pub imported_schemas: HashSet<String>,
    pub seen_empty: bool,
    pub seen_copy: bool,
    pub seen_construction: bool,
    pub seen_revalidation: bool,
    pub seen_ordering: bool,
    pub declared: HashSet<&'a str>,
    pub seen_space: bool,
    pub seen_collation: bool,
    pub formats: Vec<DecimalFormatSpec<'a>>,
    pub module_uri: Option<String>,
    pub module_prefix: Option<&'a str>,
}

pub(in crate::query) fn parse(
    source: &str,
    context: &StaticContext,
    language: Language,
    target: Option<&str>,
) -> Result<(Expr, StaticContext, Externals, Declarations), Error> {
    if language == Language::XQuery
        && let Some(offset) = source.find(crate::import::invalid_xml_char)
    {
        return Err(Error::new(
            source,
            offset,
            XPST0003,
            "illegal character in XQuery source",
        ));
    }
    let mut p = Parser::new(source, context, language)?;
    p.parse_version_decl()?;
    let mut compiled = init_static_context(context, language);
    let mut state = PrologState::default();
    let mut declarations = Declarations::default();
    p.parse_module_header(target, &mut compiled, &mut state)?;
    p.parse_prolog_setters(context, &mut compiled, &mut state, &mut declarations)?;
    super::imports::install_decimal_formats(source, &mut compiled, state.formats)?;
    let mut bindings = Vec::new();
    if language == Language::XQuery {
        if let Some(e) = state.missing_schema.take() {
            return Err(e);
        }
        p.context = &compiled;
        p.parse_prolog_declarations(
            target,
            state.module_uri.as_deref(),
            &mut declarations,
            &mut bindings,
        )?;
    }
    p.reject_misplaced_setter()?;
    let expr = p.parse_query_body(target)?;
    p.check_trailing_input(&expr)?;
    if state.module_uri.as_deref() != target {
        return Err(p.coded(XQST0059, "library target namespace differs from import"));
    }
    // Calls may resolve to a later declaration or an imported updating
    // function. Classify result positions only after linking the whole graph.
    declarations.updates = p.updates;
    declarations.transforms = p.transforms;
    declarations.inlines = p.inlines;
    declarations.pending = p.pending;
    // Every global is in scope throughout its module, including in
    // earlier initializers. Local FLWOR bindings remain sequential.
    p.externals.retain(|(name, _)| !p.scope.contains(name));
    declarations.globals = bindings;
    let externals = p.externals;
    Ok((expr, compiled, externals, declarations))
}

fn init_static_context(context: &StaticContext, language: Language) -> StaticContext {
    let mut compiled = context.clone();
    if language == Language::XQuery {
        compiled
            .namespaces
            .entry("output".into())
            .or_insert_with(|| "http://www.w3.org/2010/xslt-xquery-serialization".into());
        compiled
            .namespaces
            .entry("local".into())
            .or_insert_with(|| "http://www.w3.org/2005/xquery-local-functions".into());
    }
    compiled
}

impl<'a, 'c> Parser<'a, 'c> {
    fn parse_version_decl(&mut self) -> Result<(), Error> {
        if self.language != Language::XQuery
            || self.peek() != "xquery"
            || !(self.next_is("version") || self.next_is("encoding"))
        {
            return Ok(());
        }
        self.pos += 1;
        if self.take("version") {
            let version = self.prolog_literal()?;
            if !matches!(version.as_str(), "1.0" | "3.0" | "3.1") {
                return Err(self.coded(XQST0031, "unsupported XQuery version"));
            }
        }
        if self.take("encoding") {
            // The API takes decoded Unicode, so only the encoding name's syntax applies.
            let name = self.prolog_literal()?;
            if !name.starts_with(|c: char| c.is_ascii_alphabetic())
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(self.coded(XQST0087, "invalid encoding name"));
            }
        }
        self.require_keyword(";", "expected ; after version declaration")
    }

    fn parse_module_header(
        &mut self,
        target: Option<&str>,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        if target.is_some() {
            if !self.take("module") || !self.take("namespace") {
                return Err(self.coded(XQST0059, "expected a library module"));
            }
            state.module_prefix = Some(self.peek());
            let namespace = self.module_namespace(true, compiled, &mut state.declared, None)?;
            state.module_uri = Some(namespace);
            self.require(";")?;
        } else if self.language == Language::XQuery
            && self.peek() == "module"
            && self.next_is("namespace")
        {
            return Err(self.coded(
                XPST0003,
                "a library module cannot be executed as a main query",
            ));
        }
        Ok(())
    }

    fn parse_prolog_setters(
        &mut self,
        base_context: &StaticContext,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        while self.language == Language::XQuery
            && (self.peek() == "declare"
                || self.peek() == "import" && (self.next_is("module") || self.next_is("schema")))
        {
            if self.take("import") {
                self.parse_import_decl(compiled, state, declarations)?;
                continue;
            }
            if self.next_is("revalidation") {
                self.parse_revalidation_decl(state, declarations)?;
                continue;
            }
            if self.next_is("construction") || self.next_is("ordering") {
                self.parse_mode_decl(state, declarations)?;
                continue;
            }
            if self.is_decimal_format_decl() {
                self.parse_decimal_format_decl(state)?;
                continue;
            }
            if self.is_default_decl("order") {
                self.parse_default_order_decl(compiled, state)?;
                continue;
            }
            if self.next_is("base-uri") {
                self.parse_base_uri_decl(base_context, compiled, state)?;
                continue;
            }
            if self.next_is("boundary-space") {
                self.parse_boundary_space_decl(state)?;
                continue;
            }
            if self.next_is("copy-namespaces") {
                self.parse_copy_namespaces_decl(compiled, state)?;
                continue;
            }
            if self.is_default_decl("function") {
                self.parse_default_function_ns(compiled, state)?;
                continue;
            }
            if self.namespace_declaration(compiled, &mut state.declared)? {
                continue;
            }
            if !self.declares_collation() {
                break;
            }
            self.parse_default_collation(compiled, state)?;
        }
        Ok(())
    }

    fn is_default_decl(&self, keyword: &str) -> bool {
        self.next_is("default")
            && self
                .tokens
                .get(self.pos + 2)
                .is_some_and(|t| t.text == keyword)
    }

    fn is_decimal_format_decl(&self) -> bool {
        self.next_is("decimal-format") || self.is_default_decl("decimal-format")
    }

    fn parse_revalidation_decl(
        &mut self,
        state: &mut PrologState<'a>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        if state.seen_revalidation {
            return Err(self.coded(XUST0003, "duplicate revalidation declaration"));
        }
        state.seen_revalidation = true;
        self.pos += 2;
        declarations.revalidation = match self.peek() {
            "skip" => update::Revalidation::Skip,
            "strict" => update::Revalidation::Strict,
            "lax" => update::Revalidation::Lax,
            _ => return Err(self.coded(XPST0003, "expected revalidation mode")),
        };
        self.pos += 1;
        self.require(";")
    }

    // Stable document order is also a permitted implementation of unordered mode.
    fn parse_mode_decl(
        &mut self,
        state: &mut PrologState<'a>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        let ordering = self.next_is("ordering");
        let (seen, duplicate, modes) = if ordering {
            (&mut state.seen_ordering, XQST0065, ["ordered", "unordered"])
        } else {
            (
                &mut state.seen_construction,
                XQST0067,
                ["preserve", "strip"],
            )
        };
        if *seen {
            return Err(self.coded(duplicate, "duplicate mode declaration"));
        }
        *seen = true;
        self.pos += 2;
        if !modes.contains(&self.peek()) {
            return Err(self.coded(XPST0003, "invalid mode declaration"));
        }
        if !ordering {
            declarations.strip_types = self.peek() == "strip";
        }
        self.pos += 1;
        self.require(";")
    }

    fn parse_default_order_decl(
        &mut self,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        if state.seen_empty {
            return Err(self.coded(XQST0069, "duplicate default empty order"));
        }
        state.seen_empty = true;
        self.pos += DEFAULT_DECL_TOKENS;
        self.require_keyword("empty", "expected empty")?;
        compiled.empty_greatest = self.empty_order()?;
        self.require(";")
    }

    fn uri_literal(&mut self, msg: &str) -> Result<(usize, String), Error> {
        let literal = self.peek();
        if !literal.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, msg));
        }
        let offset = self.tokens[self.pos].start;
        Ok((offset, self.string_literal(literal)?))
    }

    fn parse_base_uri_decl(
        &mut self,
        base_context: &StaticContext,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        if state.seen_base {
            return Err(self.coded(XQST0032, "duplicate base URI"));
        }
        state.seen_base = true;
        self.pos += 2;
        let (offset, uri) = self.uri_literal("expected base URI")?;
        let resolved =
            functions::resolve_uri(&uri, base_context.base_uri.as_deref()).map_err(|(code, msg)| {
                Error::new(
                    self.source,
                    offset,
                    if code == FONS0005 { XPST0001 } else { XQST0046 },
                    msg,
                )
            })?;
        compiled
            .set_base_uri(&resolved)
            .map_err(|_| Error::new(self.source, offset, XQST0046, "invalid base URI"))?;
        self.require(";")
    }

    fn parse_boundary_space_decl(&mut self, state: &mut PrologState<'a>) -> Result<(), Error> {
        if state.seen_space {
            return Err(self.coded(XQST0068, "duplicate boundary-space declaration"));
        }
        state.seen_space = true;
        self.pos += 2;
        self.preserve_space = self.keyword_flag("preserve", "strip", "expected preserve or strip")?;
        self.require(";")
    }

    fn parse_copy_namespaces_decl(
        &mut self,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        if state.seen_copy {
            return Err(self.coded(XQST0055, "duplicate copy-namespaces declaration"));
        }
        state.seen_copy = true;
        self.pos += 2;
        let preserve =
            self.keyword_flag("preserve", "no-preserve", "expected preserve or no-preserve")?;
        self.require_keyword(",", "expected comma after preservation mode")?;
        let inherit =
            self.keyword_flag("inherit", "no-inherit", "expected inherit or no-inherit")?;
        self.require_keyword(";", "expected semicolon after copy-namespaces")?;
        compiled.copy_namespaces = CopyNamespaces { preserve, inherit };
        Ok(())
    }

    fn parse_default_function_ns(
        &mut self,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        if state.seen_function_namespace {
            return Err(self.coded(XQST0066, "duplicate default function namespace"));
        }
        state.seen_function_namespace = true;
        self.pos += DEFAULT_DECL_TOKENS;
        self.require("namespace")?;
        let (_, uri) = self.uri_literal("expected namespace URI")?;
        if !crate::storage::valid_declaration("", &uri) {
            return Err(self.coded(XQST0070, "reserved namespace binding"));
        }
        compiled.function_namespace = uri;
        self.require(";")
    }

    fn parse_default_collation(
        &mut self,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        if state.seen_collation {
            return Err(self.coded(XQST0038, "duplicate default collation"));
        }
        state.seen_collation = true;
        self.pos += DEFAULT_DECL_TOKENS;
        let (offset, uri) = self.uri_literal("expected collation URI")?;
        compiled.collation = Collation::resolve_at(&uri, compiled.base_uri.as_deref())
            .map_err(|_| Error::new(self.source, offset, XQST0038, "unknown default collation"))?;
        self.require(";")
    }

    fn reject_misplaced_setter(&self) -> Result<(), Error> {
        if self.language == Language::XQuery
            && self.peek() == "declare"
            && (self.next_is("namespace")
                || self.next_is("base-uri")
                || self.next_is("element")
                || self.next_is("default")
                    && self
                        .tokens
                        .get(self.pos + 2)
                        .is_some_and(|t| matches!(t.text, "element" | "function")))
        {
            return Err(self.coded(
                XPST0003,
                "invalid or misplaced namespace or base URI declaration",
            ));
        }
        Ok(())
    }

    fn parse_query_body(&mut self, target: Option<&str>) -> Result<Expr, Error> {
        if target.is_some() {
            if !self.peek().is_empty() {
                return Err(if matches!(self.peek(), "declare" | "import") {
                    self.error("unsupported library declaration")
                } else {
                    self.coded(XPST0003, "unexpected library query body")
                });
            }
            return Ok(Expr {
                offset: 0,
                kind: Kind::Sequence(vec![]),
            });
        }
        self.sequence()
    }

    fn check_trailing_input(&self, expr: &Expr) -> Result<(), Error> {
        if self.peek().is_empty() {
            return Ok(());
        }
        if matches!(expr.kind, Kind::Type(..))
            && (self.peek() == "?" || self.tokens[self.pos - 1].text == "?")
        {
            return Err(self.coded(XPST0003, "parenthesize the type expression before lookup"));
        }
        if self.peek() == "declare" && self.language == Language::XQuery {
            return Err(self.coded(XPST0003, "declaration after query body"));
        }
        if self.language == Language::XQuery
            && self.pos == 1
            && matches!(self.tokens[0].text, "switch" | "typeswitch")
            && self.tokens[self.pos..].iter().any(|t| t.text == "case")
        {
            return Err(self.coded(XPST0003, "expected parenthesized switch operand"));
        }
        if self.language == Language::XQuery
            && self.pos > 0
            && matches!(self.tokens[self.pos - 1].text, "return" | "xquery")
        {
            return Err(self.coded(XPST0003, "misplaced query keyword"));
        }
        if matches!(self.peek(), ":" | "$" | "of" | "as") {
            return Err(self.coded(XPST0003, "unexpected token after expression"));
        }
        Err(self.coded(XPST0003, "unexpected trailing input"))
    }
}
