//! Decimal formats belong to the static context of the defining module.
use super::*;
use crate::import::ncname;
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub(super) struct DecimalFormat {
    pub decimal: char,
    pub grouping: char,
    pub exponent: char,
    pub minus: char,
    pub percent: char,
    pub per_mille: char,
    pub zero: char,
    pub digit: char,
    pub separator: char,
    pub infinity: String,
    pub nan: String,
}

impl Default for DecimalFormat {
    fn default() -> Self {
        Self {
            decimal: '.',
            grouping: ',',
            exponent: 'e',
            minus: '-',
            percent: '%',
            per_mille: '‰',
            zero: '0',
            digit: '#',
            separator: ';',
            infinity: "Infinity".into(),
            nan: "NaN".into(),
        }
    }
}

impl DecimalFormat {
    fn parse(properties: &[(&str, &str)]) -> Result<Self, ErrorCode> {
        let mut f = Self::default();
        let mut seen = HashSet::new();
        for &(name, value) in properties {
            if !seen.insert(name) {
                return Err(XQST0114);
            }
            let field = match name {
                "decimal-separator" => &mut f.decimal,
                "grouping-separator" => &mut f.grouping,
                "exponent-separator" => &mut f.exponent,
                "minus-sign" => &mut f.minus,
                "percent" => &mut f.percent,
                "per-mille" => &mut f.per_mille,
                "zero-digit" => &mut f.zero,
                "digit" => &mut f.digit,
                "pattern-separator" => &mut f.separator,
                "infinity" => {
                    f.infinity = value.into();
                    continue;
                }
                "NaN" => {
                    f.nan = value.into();
                    continue;
                }
                _ => return Err(XPST0003),
            };
            let mut chars = value.chars();
            *field = chars.next().ok_or(XQST0097)?;
            if chars.next().is_some() {
                return Err(XQST0097);
            }
        }
        if zero(f.zero) != Some(f.zero as u32) {
            return Err(XQST0097);
        }
        let mut active = HashSet::new();
        for c in [
            f.decimal,
            f.grouping,
            f.exponent,
            f.percent,
            f.per_mille,
            f.digit,
            f.separator,
        ] {
            if f.is_digit(c) || !active.insert(c) {
                return Err(XQST0098);
            }
        }
        Ok(f)
    }

    pub fn is_digit(&self, c: char) -> bool {
        (self.zero as u32..self.zero as u32 + 10).contains(&(c as u32))
    }

    pub fn output(&self, c: char) -> char {
        match c {
            '0'..='9' => char::from_u32(self.zero as u32 + (c as u32 - '0' as u32)).unwrap(),
            '.' => self.decimal,
            ',' => self.grouping,
            'e' => self.exponent,
            '-' => self.minus,
            _ => c,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub(super) struct DecimalFormats {
    pub default: DecimalFormat,
    pub named: HashMap<QName, DecimalFormat>,
}

pub(super) fn resolve(name: &str, ns: &HashMap<String, String>) -> Result<QName, ErrorCode> {
    let name = name.trim_matches([' ', '\t', '\r', '\n']);
    let (uri, local) = if let Some(eq) = name.strip_prefix("Q{") {
        let (uri, local) = eq.split_once('}').ok_or(XPST0003)?;
        if uri.contains('{') {
            return Err(XPST0003);
        }
        (
            uri.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
            local,
        )
    } else if let Some((prefix, local)) = name.split_once(':') {
        if !ncname(prefix) {
            return Err(XPST0003);
        }
        (ns.get(prefix).ok_or(XPST0081)?.clone(), local)
    } else {
        (String::new(), name)
    };
    if !ncname(local) {
        return Err(XPST0003);
    }
    Ok(QName {
        uri,
        local: local.into(),
    })
}

impl StaticContext {
    /// Configure the default (None) or a named decimal format for future
    /// compilations. Accepts a lexical QName or EQName and XQuery property names.
    pub fn set_decimal_format(
        &mut self,
        name: Option<&str>,
        properties: &[(&str, &str)],
    ) -> Result<(), ErrorCode> {
        let name = name.map(|s| resolve(s, &self.namespaces)).transpose()?;
        self.install_decimal_format(name, properties)
    }

    pub(super) fn install_decimal_format(
        &mut self,
        name: Option<QName>,
        properties: &[(&str, &str)],
    ) -> Result<(), ErrorCode> {
        let format = DecimalFormat::parse(properties)?;
        let formats = Arc::make_mut(&mut self.formats);
        if let Some(name) = name {
            formats.named.insert(name, format);
        } else {
            formats.default = format;
        }
        Ok(())
    }
}

pub(super) fn zero(c: char) -> Option<u32> {
    use icu_properties::{GeneralCategory, maps};
    if c.is_ascii_digit() {
        return Some('0' as u32);
    }
    let decimal = |c| maps::general_category().get(c) == GeneralCategory::DecimalNumber;
    if !decimal(c) {
        return None;
    }
    let mut start = c as u32;
    while char::from_u32(start - 1).is_some_and(decimal) {
        start -= 1
    }
    Some(c as u32 - (c as u32 - start) % 10)
}
