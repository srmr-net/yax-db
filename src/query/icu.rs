#![allow(unsafe_code)]
//! Read-only ICU4C handles. All input lengths are explicit, including embedded NULs.
use std::{
    cmp::Ordering,
    ffi::{CString, c_char, c_void},
    ptr::NonNull,
};

const WORDS_BUF_LEN: usize = 1024;
const DATE_NAME_BUF_LEN: usize = 128;
const ZONE_NAME_BUF_LEN: usize = 64;
unsafe extern "C" {
    fn yax_zone(
        id: *const u16,
        len: i32,
        instant: f64,
        minutes: *mut i32,
        out: *mut u16,
        cap: i32,
    ) -> i32;
    fn yax_date_name(lang: *const c_char, month: i32, index: i32, out: *mut u16, cap: i32) -> i32;
    fn yax_open(locale: *const c_char, numeric: *mut i32) -> *mut c_void;
    fn yax_close(c: *mut c_void);
    fn yax_key(c: *const c_void, s: *const u16, n: i32, key: *mut u8, cap: i32) -> i32;
    fn yax_compare(c: *const c_void, a: *const u8, n: i32, b: *const u8, m: i32) -> i32;
    fn yax_words(
        lang: *const c_char,
        n: i64,
        rule: *const u16,
        rule_len: i32,
        out: *mut u16,
        cap: i32,
    ) -> i32;
}
#[derive(Debug)]
pub(super) struct Collator {
    handle: NonNull<c_void>,
    pub numeric: bool,
}
// SAFETY: ICU permits concurrent const operations. Configuration is complete
// before publication and Drop has exclusive ownership of the handle.
unsafe impl Send for Collator {}
unsafe impl Sync for Collator {}
impl Drop for Collator {
    fn drop(&mut self) {
        unsafe { yax_close(self.handle.as_ptr()) }
    }
}
impl Collator {
    pub fn new(locale: &str) -> Option<Self> {
        let locale = CString::new(locale).ok()?;
        let mut numeric = 0;
        let handle = NonNull::new(unsafe { yax_open(locale.as_ptr(), &mut numeric) })?;
        Some(Self {
            handle,
            numeric: numeric != 0,
        })
    }
    pub fn compare(&self, a: &str, b: &str) -> Ordering {
        let (Ok(n), Ok(m)) = (a.len().try_into(), b.len().try_into()) else {
            return self.key(a).cmp(&self.key(b));
        };
        unsafe { yax_compare(self.handle.as_ptr(), a.as_ptr(), n, b.as_ptr(), m) }.cmp(&0)
    }
    pub fn key(&self, s: &str) -> Vec<u8> {
        let input: Vec<_> = s.encode_utf16().collect();
        let n = input.len().try_into().expect("ICU string length");
        let mut key = vec![0; 128];
        loop {
            // ICU returns the required length including the terminator on overflow.
            let len = unsafe {
                yax_key(
                    self.handle.as_ptr(),
                    input.as_ptr(),
                    n,
                    key.as_mut_ptr(),
                    key.len() as i32,
                )
            } as usize;
            if len <= key.len() {
                key.truncate(len);
                return key;
            }
            key.resize(len, 0);
        }
    }
}
pub(super) fn words(lang: &str, n: i64, modifier: &str) -> Option<String> {
    let lang = CString::new(lang).ok()?;
    let variant = modifier
        .strip_prefix("o(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or("");
    let rule = match (
        modifier.starts_with('o'),
        lang.to_bytes().split(|&b| b == b'-').next()?,
        variant,
    ) {
        (_, _, s) if s.starts_with('%') => s,
        (false, _, _) => "",
        (true, b"de", "-es") => "%spellout-ordinal-s",
        (true, b"de", "-en") => "%spellout-ordinal-n",
        (true, b"de", "-er") => "%spellout-ordinal-r",
        (true, b"fr" | b"it", "-a") => "%spellout-ordinal-feminine",
        (true, b"fr" | b"it", _) => "%spellout-ordinal-masculine",
        _ => "%spellout-ordinal",
    };
    let rule: Vec<_> = rule.encode_utf16().collect();
    let mut buf = [0; WORDS_BUF_LEN];
    let len = unsafe {
        yax_words(
            lang.as_ptr(),
            n,
            rule.as_ptr(),
            rule.len().try_into().ok()?,
            buf.as_mut_ptr(),
            buf.len() as i32,
        )
    };
    String::from_utf16(buf.get(..len as usize)?).ok()
}
pub(super) fn date_name(lang: &str, month: bool, index: u32) -> Option<String> {
    let lang = CString::new(lang).ok()?;
    let mut buf = [0; DATE_NAME_BUF_LEN];
    // SAFETY: ICU receives a NUL-terminated locale and the capacity in UTF-16 units.
    let len = unsafe {
        yax_date_name(
            lang.as_ptr(),
            month.into(),
            index as i32,
            buf.as_mut_ptr(),
            buf.len() as i32,
        )
    };
    String::from_utf16(buf.get(..len as usize)?).ok()
}

pub(super) fn zone(place: &str, instant: i64, offset: i16) -> Option<(i16, String)> {
    let place = if place.len() == 2 {
        place.to_ascii_uppercase()
    } else {
        place.to_owned()
    };
    let id: Vec<u16> = place.encode_utf16().collect();
    let mut out = [0u16; ZONE_NAME_BUF_LEN];
    let mut minutes = i32::from(offset);
    // SAFETY: ICU borrows the input and writes at most out.len() UTF-16 units.
    let n = unsafe {
        yax_zone(
            id.as_ptr(),
            id.len().try_into().ok()?,
            instant as f64,
            &mut minutes,
            out.as_mut_ptr(),
            out.len() as i32,
        )
    };
    let name = String::from_utf16(out.get(..usize::try_from(n).ok()?)?).ok()?;
    Some((minutes.try_into().ok()?, name))
}
