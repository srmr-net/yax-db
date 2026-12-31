//! XPath collation URIs, ordering and searches in the original UTF-8 text.
use super::icu::Collator;
use super::{ErrorCode, ErrorCode::FOCH0002};
use icu_locid::Locale;
use icu_properties::{GeneralCategory, maps};
use percent_encoding::percent_decode_str;
use std::{borrow::Cow, cell::RefCell, cmp::Ordering, collections::HashMap, ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

const CODEPOINT: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";
const ASCII: &str = "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
const UNICODE: &str = "http://www.w3.org/2005/xpath-functions/collation/unicode-case-insensitive";
const UCA: &str = "http://www.w3.org/2013/collation/UCA";
const MAX_CACHED_URI_LEN: usize = 4096;

#[derive(Debug, Clone, Default)]
pub(crate) enum Collation {
    #[default]
    Codepoint,
    AsciiInsensitive,
    UnicodeInsensitive,
    Locale(Arc<LocaleOrder>),
}

#[derive(Debug)]
pub(crate) struct LocaleOrder {
    uri: String,
    collator: Collator,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Search {
    Anywhere,
    Prefix,
    Suffix,
}

impl Collation {
    pub(crate) fn uri(&self) -> &str {
        match self {
            Self::Codepoint => CODEPOINT,
            Self::AsciiInsensitive => ASCII,
            Self::UnicodeInsensitive => UNICODE,
            Self::Locale(order) => &order.uri,
        }
    }
    pub(super) fn resolve_at(uri: &str, base: Option<&str>) -> Result<Self, ErrorCode> {
        let uri = super::functions::resolve_uri(uri, base).map_err(|_| FOCH0002)?;
        Self::resolve(&uri)
    }
    pub(crate) fn resolve(uri: &str) -> Result<Self, ErrorCode> {
        match uri {
            CODEPOINT => Ok(Self::Codepoint),
            // The FOTS catalog defines this URI for ASCII letters only.
            ASCII | "http://www.w3.org/2010/09/qt-fots-catalog/collation/caseblind" => {
                Ok(Self::AsciiInsensitive)
            }
            UNICODE => Ok(Self::UnicodeInsensitive),
            _ if uri.split('?').next() == Some(UCA) => {
                // An explicit URI in a predicate is often evaluated once
                // per node. Retain just the most recent collator per thread.
                thread_local! {
                    static LAST: RefCell<Option<Arc<LocaleOrder>>> = const { RefCell::new(None) };
                }
                LAST.with_borrow_mut(|last| {
                    if let Some(order) = last
                        && order.uri == uri
                    {
                        return Ok(Self::Locale(order.clone()));
                    }
                    let order = Arc::new(LocaleOrder::new(uri)?);
                    if uri.len() <= MAX_CACHED_URI_LEN {
                        *last = Some(order.clone())
                    }
                    Ok(Self::Locale(order))
                })
            }
            _ => Err(FOCH0002),
        }
    }
    pub(crate) fn compare(&self, a: &str, b: &str) -> Ordering {
        match self {
            Self::Locale(order) => order.collator.compare(a, b),
            _ => self.key(a).cmp(&self.key(b)),
        }
    }
    pub(crate) fn sort_key(&self, s: &str) -> Vec<u8> {
        match self {
            Self::Locale(order) => order.collator.key(s),
            _ => self.key(s).as_bytes().to_vec(),
        }
    }
    pub(super) fn key<'s>(&self, s: &'s str) -> Cow<'s, str> {
        match self {
            Self::Codepoint => s.into(),
            Self::AsciiInsensitive => s.to_ascii_lowercase().into(),
            Self::UnicodeInsensitive => {
                let mapper = icu_casemap::CaseMapper::new();
                s.chars()
                    .map(|c| mapper.simple_fold(c))
                    .collect::<String>()
                    .into()
            }
            Self::Locale(_) => unreachable!("locale comparisons require a collator"),
        }
    }

    pub(super) fn find(&self, source: &str, needle: &str, mode: Search) -> Option<Range<usize>> {
        if let Self::Locale(order) = self {
            return order.find(source, needle, mode);
        }
        let (a, b) = (self.key(source), self.key(needle));
        let start = match mode {
            Search::Anywhere => a.find(b.as_ref())?,
            Search::Prefix => {
                a.strip_prefix(b.as_ref())?;
                0
            }
            Search::Suffix => a.strip_suffix(b.as_ref())?.len(),
        };
        // Simple folding preserves character positions but can change UTF-8 widths.
        let original = |byte| {
            if matches!(self, Self::UnicodeInsensitive) {
                source
                    .char_indices()
                    .nth(a[..byte].chars().count())
                    .map_or(source.len(), |p| p.0)
            } else {
                byte
            }
        };
        Some(original(start)..original(start + b.len()))
    }
}

impl LocaleOrder {
    fn new(uri: &str) -> Result<Self, ErrorCode> {
        let mut params = HashMap::new();
        let decode = |s: &str| {
            percent_decode_str(s)
                .decode_utf8()
                .map(|v| v.into_owned())
                .map_err(|_| FOCH0002)
        };
        if let Some((_, query)) = uri.split_once('?') {
            for pair in query.split(';').filter(|s| !s.is_empty()) {
                let (key, value) = pair.split_once('=').ok_or(FOCH0002)?;
                params.insert(decode(key)?, decode(value)?);
            }
        }
        let fallback = match params.remove("fallback").as_deref() {
            None | Some("yes") => true,
            Some("no") => false,
            _ => return Err(FOCH0002),
        };
        let mut locale = Locale::default();
        let mut options = Vec::new();
        let mut blanked = false;
        for (key, value) in params {
            match (key.as_str(), value.as_str()) {
                ("lang", lang) => match lang.parse::<Locale>() {
                    Ok(l) => locale = l,
                    Err(_) if fallback => (),
                    Err(_) => return Err(FOCH0002),
                },
                ("alternate", "blanked") => {
                    blanked = true;
                    options.push(("ka", "shifted"));
                }
                ("strength", "primary" | "1") => options.push(("ks", "level1")),
                ("strength", "secondary" | "2") => options.push(("ks", "level2")),
                ("strength", "tertiary" | "3") => options.push(("ks", "level3")),
                ("strength", "quaternary" | "4") => options.push(("ks", "level4")),
                ("strength", "identical" | "5") => options.push(("ks", "identic")),
                ("caseFirst", "upper") => options.push(("kf", "upper")),
                ("caseFirst", "lower") => options.push(("kf", "lower")),
                ("caseFirst", "off") => options.push(("kf", "false")),
                ("caseLevel", "yes") => options.push(("kc", "true")),
                ("caseLevel", "no") => options.push(("kc", "false")),
                ("numeric", "yes") => options.push(("kn", "true")),
                ("numeric", "no") => options.push(("kn", "false")),
                ("backwards", "yes") => options.push(("kb", "true")),
                ("backwards", "no") => options.push(("kb", "false")),
                ("alternate", "non-ignorable") => options.push(("ka", "noignore")),
                ("alternate", "shifted") => options.push(("ka", "shifted")),
                ("maxVariable", "space") => options.push(("kv", "space")),
                ("maxVariable", "punct") => options.push(("kv", "punct")),
                ("maxVariable", "symbol") => options.push(("kv", "symbol")),
                ("maxVariable", "currency") => options.push(("kv", "currency")),
                ("normalization", "yes" | "no") => (),
                _ if fallback => (),
                _ => return Err(FOCH0002),
            }
        }
        // Blanked variables have no quaternary weight. Identical strength
        // still distinguishes strings that differ after decomposition.
        for (key, value) in options {
            let value = if blanked && value == "level4" {
                "level3"
            } else {
                value
            };
            locale.extensions.unicode.keywords.set(
                key.parse().map_err(|_| FOCH0002)?,
                value.parse().map_err(|_| FOCH0002)?,
            );
        }
        let collator = Collator::new(&locale.to_string()).ok_or(FOCH0002)?;
        Ok(Self {
            uri: uri.into(),
            collator,
        })
    }

    fn find(&self, source: &str, needle: &str, mode: Search) -> Option<Range<usize>> {
        let cmp = |s: &str| self.collator.compare(s, needle);
        if cmp("").is_eq() {
            return Some(0..0);
        }
        // Never cut a combining sequence or a numeric collation unit in two.
        let numeric = self.collator.numeric;
        let mut boundaries = Vec::new();
        let mut prev_digit = false;
        for (offset, cluster) in source.grapheme_indices(true) {
            let digit = numeric
                && maps::general_category().get(cluster.chars().next()?)
                    == GeneralCategory::DecimalNumber;
            if !(prev_digit && digit) {
                boundaries.push(offset)
            }
            prev_digit = digit;
        }
        boundaries.push(source.len());
        for (i, pair) in boundaries.windows(2).enumerate() {
            let start = pair[0];
            // Ignore leading zero-weight characters, leaving them in the
            // original prefix returned by substring-before.
            if self.collator.compare(&source[start..pair[1]], "").is_eq() {
                continue;
            }
            if mode == Search::Suffix {
                if cmp(&source[start..]).is_eq() {
                    return Some(start..source.len());
                }
                continue;
            }
            let ends = &boundaries[i + 1..];
            // Find the shortest matching prefix, so trailing ignorables
            // remain in substring-after. Verify equality at full strength.
            let pos = ends.partition_point(|&end| cmp(&source[start..end]).is_lt());
            if let Some(&end) = ends.get(pos)
                && cmp(&source[start..end]).is_eq()
            {
                return Some(start..end);
            }
            if mode == Search::Prefix {
                break;
            }
        }
        None
    }
}
