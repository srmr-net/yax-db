//! Module, schema, namespace, decimal-format, and collation prolog helpers.
use super::prolog::{DecimalFormatSpec, PrologState};
use super::{
    DEFAULT_DECL_TOKENS, Declarations, Error, Parser, StaticContext, modules, ncname,
    resolve_eqname,
};
use crate::query::ErrorCode::{
    XPST0003, XQST0033, XQST0046, XQST0047, XQST0057, XQST0058, XQST0059, XQST0066, XQST0070,
    XQST0088, XQST0111,
};
use std::collections::HashSet;

pub(super) fn install_decimal_formats(
    source: &str,
    compiled: &mut StaticContext,
    formats: Vec<DecimalFormatSpec<'_>>,
) -> Result<(), Error> {
    // Prefixes may be declared later in the same prolog.
    let mut seen_formats = HashSet::new();
    for (offset, name, properties) in formats {
        let invalid = |code| Error::new(source, offset, code, "invalid decimal format declaration");
        let name = name
            .as_deref()
            .map(|s| resolve_eqname(s, &compiled.namespaces))
            .transpose()
            .map_err(invalid)?;
        if !seen_formats.insert(name.clone()) {
            return Err(invalid(XQST0111));
        }
        let properties: Vec<_> = properties.iter().map(|(k, v)| (*k, v.as_str())).collect();
        compiled
            .install_decimal_format(name, &properties)
            .map_err(invalid)?;
    }
    Ok(())
}

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn parse_import_decl(
        &mut self,
        compiled: &mut StaticContext,
        state: &mut PrologState<'a>,
        declarations: &mut Declarations,
    ) -> Result<(), Error> {
        if self.take("schema") {
            if let Err(e) =
                self.schema_import(compiled, &mut state.declared, &mut state.imported_schemas)
            {
                if e.code != XQST0059 {
                    return Err(e);
                }
                state.missing_schema.get_or_insert(e);
            }
            return Ok(());
        }
        let offset = self.tokens[self.pos - 1].start;
        self.require("module")?;
        let prefix = self.take("namespace");
        let namespace = self.module_namespace(
            prefix,
            compiled,
            &mut state.declared,
            state.module_prefix.zip(state.module_uri.as_deref()),
        )?;
        if declarations
            .imports
            .iter()
            .any(|i| i.namespace == namespace)
        {
            return Err(self.coded(XQST0047, "duplicate module import"));
        }
        let mut locations = vec![];
        if self.take("at") {
            loop {
                locations.push(self.module_literal()?);
                if !self.take(",") {
                    break;
                }
            }
        }
        self.require(";")?;
        declarations.imports.push(modules::Import {
            namespace,
            locations,
            offset,
        });
        Ok(())
    }

    pub(super) fn parse_decimal_format_decl(
        &mut self,
        state: &mut PrologState<'a>,
    ) -> Result<(), Error> {
        let offset = self.tokens[self.pos].start;
        self.pos += 1;
        let default = self.take("default");
        self.require("decimal-format")?;
        let name = if default {
            None
        } else {
            let token = self.peek();
            if token.is_empty() {
                return Err(self.coded(XPST0003, "expected decimal format name"));
            }
            let name = if let Some(eq) = token.strip_prefix("Q{") {
                let (uri, local) = eq
                    .split_once('}')
                    .ok_or_else(|| self.coded(XPST0003, "invalid EQName"))?;
                format!("Q{{{}}}{local}", self.expanded_uri(uri)?)
            } else {
                token.to_owned()
            };
            self.pos += 1;
            Some(name)
        };
        let mut properties = Vec::new();
        while !self.take(";") {
            let key = self.peek();
            if !self.next_is("=") {
                return Err(self.coded(XPST0003, "expected decimal format property assignment"));
            }
            self.pos += 2;
            let literal = self.peek();
            if !literal.starts_with(['\'', '"']) {
                return Err(self.coded(XPST0003, "expected decimal format string literal"));
            }
            properties.push((key, self.string_literal(literal)?));
        }
        state.formats.push((offset, name, properties));
        Ok(())
    }

    pub(super) fn prolog_literal(&mut self) -> Result<String, Error> {
        let token = self.peek();
        if !token.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected a string literal"));
        }
        self.string_literal(token)
    }
    pub(super) fn module_literal(&mut self) -> Result<String, Error> {
        let token = self.peek();
        if !token.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected module URI literal"));
        }
        Ok(self
            .string_literal(token)?
            .split_ascii_whitespace()
            .collect::<Vec<_>>()
            .join(" "))
    }

    pub(super) fn schema_import(
        &mut self,
        context: &mut StaticContext,
        declared: &mut std::collections::HashSet<&'a str>,
        imports: &mut std::collections::HashSet<String>,
    ) -> Result<(), Error> {
        let prefix = if self.take("namespace") {
            let prefix = self.peek();
            if !ncname(prefix) {
                return Err(self.coded(XPST0003, "expected schema namespace prefix"));
            }
            self.pos += 1;
            self.require("=")?;
            Some(prefix)
        } else {
            if self.take("default") {
                self.require("element")?;
                self.require("namespace")?;
                Some("")
            } else {
                None
            }
        };
        let uri = self.schema_uri()?;
        if prefix.is_some_and(|p| !p.is_empty()) && uri.is_empty() {
            return Err(self.coded(XQST0057, "empty prefixed schema namespace"));
        }
        if matches!(prefix, Some("xml" | "xmlns"))
            || !crate::storage::valid_declaration(prefix.unwrap_or(""), &uri)
        {
            return Err(self.coded(XQST0070, "reserved schema namespace binding"));
        }
        let mut locations = vec![];
        if self.take("at") {
            loop {
                locations.push(self.schema_uri()?);
                if !self.take(",") {
                    break;
                }
            }
        }
        self.require(";")?;
        if !imports.insert(uri.clone()) {
            return Err(self.coded(XQST0058, "duplicate schema import"));
        }
        if let Some(prefix) = prefix {
            if !declared.insert(prefix) {
                return Err(self.coded(
                    if prefix.is_empty() {
                        XQST0066
                    } else {
                        XQST0033
                    },
                    "duplicate namespace declaration",
                ));
            }
            context.namespace(prefix, &uri);
        }
        context
            .import_schema(&uri, &locations)
            .map_err(|m| self.coded(XQST0059, &m))
    }

    pub(super) fn schema_uri(&mut self) -> Result<String, Error> {
        let offset = self.tokens[self.pos].start;
        let uri = self.module_literal()?;
        iri_string::types::IriReferenceStr::new(&uri)
            .map_err(|_| Error::new(self.source, offset, XQST0046, "invalid schema URI"))?;
        Ok(uri)
    }

    pub(super) fn module_namespace(
        &mut self,
        prefixed: bool,
        context: &mut StaticContext,
        declared: &mut std::collections::HashSet<&'a str>,
        module_binding: Option<(&str, &str)>,
    ) -> Result<String, Error> {
        let prefix = if prefixed {
            let prefix = self.peek();
            if !ncname(prefix) {
                return Err(self.coded(XPST0003, "expected module prefix"));
            }
            self.pos += 1;
            if !self.take("=") {
                return Err(self.coded(XPST0003, "expected = after module prefix"));
            }
            Some(prefix)
        } else {
            None
        };
        let uri = self.module_literal()?;
        if uri.is_empty() {
            return Err(self.coded(XQST0088, "empty module namespace"));
        }
        if let Some(prefix) = prefix {
            if matches!(prefix, "xml" | "xmlns") || !crate::storage::valid_declaration(prefix, &uri)
            {
                return Err(self.coded(XQST0070, "reserved module namespace binding"));
            }
            // A module import may repeat the library declaration's own binding.
            if !declared.insert(prefix) && module_binding != Some((prefix, uri.as_str())) {
                return Err(self.coded(XQST0033, "duplicate namespace declaration"));
            }
            context.namespace(prefix, &uri);
        }
        Ok(uri)
    }

    pub(super) fn namespace_declaration(
        &mut self,
        context: &mut StaticContext,
        declared: &mut std::collections::HashSet<&'a str>,
    ) -> Result<bool, Error> {
        let prefix = if self.next_is("namespace") {
            self.pos += 2;
            let prefix = self.peek();
            if !ncname(prefix) {
                return Err(self.coded(XPST0003, "expected namespace prefix"));
            }
            self.pos += 1;
            if !self.take("=") {
                return Err(self.coded(XPST0003, "expected = in namespace declaration"));
            }
            prefix
        } else if self.next_is("default")
            && self
                .tokens
                .get(self.pos + 2)
                .is_some_and(|t| t.text == "element")
        {
            self.pos += DEFAULT_DECL_TOKENS;
            self.require("namespace")?;
            ""
        } else {
            return Ok(false);
        };
        if !declared.insert(prefix) {
            return Err(self.coded(
                if prefix.is_empty() {
                    XQST0066
                } else {
                    XQST0033
                },
                "duplicate namespace declaration",
            ));
        }
        let literal = self.peek();
        if !literal.starts_with(['\'', '"']) {
            return Err(self.coded(XPST0003, "expected namespace URI"));
        }
        let uri = self.string_literal(literal)?;
        if matches!(prefix, "xml" | "xmlns") {
            return Err(self.coded(XQST0070, "reserved namespace prefix"));
        }
        if !prefix.is_empty() && uri.is_empty() {
            // Prolog declarations can unbind predefined prefixes. Keep the
            // declaration in the duplicate check even after removing it.
            context.namespaces.remove(prefix);
        } else {
            if !crate::storage::valid_declaration(prefix, &uri) {
                return Err(self.coded(XQST0070, "reserved namespace binding"));
            }
            context.namespace(prefix, &uri);
        }
        if !self.take(";") {
            return Err(self.coded(XPST0003, "expected semicolon after namespace declaration"));
        }
        Ok(true)
    }

    pub(super) fn declares_collation(&self) -> bool {
        self.peek() == "declare"
            && self.next_is("default")
            && self
                .tokens
                .get(self.pos + 2)
                .is_some_and(|t| t.text == "collation")
    }
}
