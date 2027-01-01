use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Visibility {
    Private,
    Public,
    Final,
    Abstract,
    Hidden,
}
impl Visibility {
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s.trim() {
            "private" => Ok(Private),
            "public" => Ok(Public),
            "final" => Ok(Final),
            "abstract" => Ok(Abstract),
            _ => Err(error("XTSE0020", s)),
        }
    }
    fn compatible(self, v: Self) -> bool {
        self == v
            || v == Hidden
            || (self != Abstract && v == Private)
            || self == Public && v == Final
    }
}
#[derive(Default)]
pub(super) struct Rules {
    rules: HashMap<Symbol, (u8, Visibility)>,
    missing_arity: Option<Error>,
}
impl Rules {
    pub(super) fn check_arities(&mut self) -> Result<()> {
        self.missing_arity.take().map_or(Ok(()), Err)
    }
    pub(super) fn contains(&self, sym: &Symbol) -> bool {
        self.rules.contains_key(sym)
    }
    pub(super) fn add(
        &mut self,
        e: Element<'_>,
        symbols: impl Iterator<Item = Symbol> + Clone,
        accept: bool,
    ) -> Result<()> {
        e.check(&["component", "names", "visibility"])?;
        if e.content().next().is_some() {
            return Err(error("XTSE0010", "visibility declaration must be empty"));
        }
        let kind = e.require("component")?.trim();
        if !matches!(
            kind,
            "*" | "function" | "template" | "variable" | "attribute-set" | "mode"
        ) {
            return Err(error("XTSE0020", kind));
        }
        let v = match e.require("visibility")?.trim() {
            "hidden" if accept => Hidden,
            s => Visibility::parse(s)?,
        };
        for token in e.require("names")?.split_ascii_whitespace() {
            if token.starts_with('#') {
                return Err(error("XTSE0020", token));
            }
            let (name, arity) = if let Some((s, n)) = token.rsplit_once('#') {
                if kind != "function" {
                    return Err(error(if accept { "XTSE3030" } else { "XTSE3020" }, token));
                }
                if s.contains('*') {
                    return Err(error("XTSE0020", token));
                }
                (
                    s,
                    Some(n.parse::<usize>().map_err(|_| error("XTSE0020", token))?),
                )
            } else {
                (token, None)
            };
            let (uri, local, rank) = if name == "*" {
                (None, None, 1)
            } else if let Some(local) = name.strip_prefix("*:") {
                if !crate::import::ncname(local) {
                    return Err(error("XTSE0020", token));
                }
                (None, Some(local.to_owned()), 2)
            } else if name.ends_with(":*") || name.starts_with("Q{") && name.ends_with("}*") {
                let q = e
                    .qname(&format!("{}x", &name[..name.len() - 1]))
                    .map_err(|_| error("XTSE0020", token))?;
                (Some(q.uri), None, 2)
            } else {
                if kind == "*" {
                    return Err(error(if accept { "XTSE3032" } else { "XTSE3022" }, token));
                }
                if kind == "function" && arity.is_none() {
                    // Check visibility conflicts before reporting a missing arity.
                    self.missing_arity =
                        Some(error(if accept { "XTSE3030" } else { "XTSE3020" }, token));
                }
                let q = e.qname(name)?;
                (Some(q.uri), Some(q.local), 4)
            };
            let mut matched = false;
            for sym in symbols.clone() {
                if sym.1.local.is_empty()
                    || kind != "*" && sym.0 != kind
                    || arity.is_some_and(|a| a != sym.2)
                    || uri.as_ref().is_some_and(|u| *u != sym.1.uri)
                    || local.as_ref().is_some_and(|l| *l != sym.1.local)
                {
                    continue;
                }
                matched = true;
                let slot = self.rules.entry(sym).or_insert((rank, v));
                if rank >= slot.0 {
                    *slot = (rank, v);
                }
            }
            if !matched && rank == 4 {
                return Err(error(if accept { "XTSE3030" } else { "XTSE3020" }, token));
            }
        }
        Ok(())
    }
    pub(super) fn expose(&self, s: &Symbol, declared: Option<Visibility>) -> Result<Visibility> {
        let Some(&(rank, v)) = self.rules.get(s) else {
            return Ok(declared.unwrap_or(Private));
        };
        if let Some(d) = declared {
            if rank < 4 {
                return Ok(d);
            }
            if !d.compatible(v) {
                return Err(error("XTSE3010", &s.1.local));
            }
        }
        if v == Abstract && declared != Some(Abstract) {
            return Err(error("XTSE3025", &s.1.local));
        }
        Ok(v)
    }
    pub(super) fn accept(
        &self,
        s: &Symbol,
        prior: Visibility,
        overridden: bool,
    ) -> Result<Visibility> {
        if let Some(&(rank, v)) = self.rules.get(s) {
            if overridden && rank == 4 {
                return Err(error("XTSE3051", &s.1.local));
            }
            if rank < 4 && (prior == Private || !prior.compatible(v)) {
                return Ok(if matches!(prior, Public | Final) {
                    Private
                } else {
                    Hidden
                });
            }
            if prior == Private || !prior.compatible(v) {
                return Err(error("XTSE3040", &s.1.local));
            }
            Ok(v)
        } else if matches!(prior, Public | Final) {
            Ok(Private)
        } else {
            Ok(Hidden)
        }
    }
}
