//! Decimal formats belong to the static context of the defining module.
use super::{Arc, ErrorCode, HashMap, StaticContext, resolve_eqname};
use super::ErrorCode::{XPST0003, XQST0097, XQST0098, XQST0114};
use crate::query::QName;
use std::collections::HashSet;

const DECIMAL_DIGIT_COUNT: u32 = 10;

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
        (self.zero as u32..self.zero as u32 + DECIMAL_DIGIT_COUNT).contains(&(c as u32))
    }

    pub fn output(&self, c: char) -> char {
        match c {
            '0'..='9' => {
                char::from_u32(self.zero as u32 + (c as u32 - '0' as u32)).unwrap_or(c)
            }
            '.' => self.decimal,
            ',' => self.grouping,
            'e' => self.exponent,
            '-' => self.minus,
            _ => c,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct DecimalFormats {
    pub(super) default: DecimalFormat,
    pub(super) named: HashMap<QName, DecimalFormat>,
}

impl StaticContext {
    // qual:api
    /// Configure the default (None) or a named decimal format for future
    /// compilations. Accepts a lexical QName or EQName and XQuery property names.
    pub fn set_decimal_format(
        &mut self,
        name: Option<&str>,
        properties: &[(&str, &str)],
    ) -> Result<(), ErrorCode> {
        let name = name
            .map(|s| resolve_eqname(s, &self.namespaces))
            .transpose()?;
        self.install_decimal_format(name, properties)
    }

    pub(crate) fn install_decimal_format(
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

pub(crate) fn zero(c: char) -> Option<u32> {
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
    Some(c as u32 - (c as u32 - start) % DECIMAL_DIGIT_COUNT)
}
