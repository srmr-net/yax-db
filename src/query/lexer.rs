use super::{Error, ErrorCode::XPST0003};
use crate::import::ncname;

#[derive(Clone, Copy, Debug)]
pub(super) struct Token<'a> {
    pub text: &'a str,
    pub start: usize,
}

use super::parser::direct;

const MAX_STRING_CONSTRUCTOR_DEPTH: usize = 64;
const STRING_CONSTRUCTOR_DELIM_LEN: usize = 3;
const PRAGMA_DELIMS_LEN: usize = 4;
const MAX_UTF8_CHAR_LEN: usize = 4;

pub(super) fn lex<'a>(
    source: &'a str,
    mut i: usize,
    xquery: bool,
    depth: usize,
    constructors: &mut direct::Constructors<'a>,
) -> Result<Vec<Token<'a>>, Error> {
    let mut out: Vec<Token> = Vec::new();
    let mut braces = 0usize;
    let mut no_pi_end = false;
    let bytes = source.as_bytes();
    while i < bytes.len() {
        let start = i;
        let rest = &source[i..];
        let error = |msg| Error::new(source, start, XPST0003, msg);
        if xquery && rest.starts_with("``[") {
            if depth >= MAX_STRING_CONSTRUCTOR_DEPTH {
                return Err(error("string constructor nesting limit exceeded"));
            }
            out.push(Token { text: "``[", start });
            i += STRING_CONSTRUCTOR_DELIM_LEN;
            // Literal spans stay in the source. Only interpolation bodies use query lexing.
            loop {
                if i == bytes.len() {
                    return Err(error("unterminated string constructor"));
                }
                if bytes[i..].starts_with(b"]``") {
                    out.push(Token {
                        text: "]``",
                        start: i,
                    });
                    i += STRING_CONSTRUCTOR_DELIM_LEN;
                    break;
                }
                if bytes[i..].starts_with(b"`{") {
                    out.push(Token {
                        text: "`{",
                        start: i,
                    });
                    let mut inner = lex(source, i + 2, true, depth + 1, constructors)?;
                    i = inner.pop().map_or(bytes.len(), |t| t.start);
                    if !bytes[i..].starts_with(b"}`") {
                        return Err(error("expected interpolation terminator"));
                    }
                    out.append(&mut inner);
                    out.push(Token {
                        text: "}`",
                        start: i,
                    });
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if xquery && rest.starts_with("(#") {
            // Pragma contents are opaque, including quotes, comments and braces.
            let end = rest[2..]
                .find("#)")
                .ok_or_else(|| error("unterminated pragma"))?
                + PRAGMA_DELIMS_LEN;
            out.push(Token {
                text: &rest[..end],
                start,
            });
            i += end;
            continue;
        }
        if xquery && rest.starts_with("#)") {
            return Err(error("unexpected pragma terminator"));
        }
        if xquery && rest.starts_with('`') {
            return Err(error("unexpected backtick"));
        }
        if rest.starts_with("(:") {
            i += 2;
            let mut depth = 1;
            while depth > 0 {
                match bytes.get(i..i + 2) {
                    Some(b"(:") => {
                        depth += 1;
                        i += 2;
                    }
                    Some(b":)") => {
                        depth -= 1;
                        i += 2;
                    }
                    Some(_) => i += 1,
                    None => return Err(error("unterminated comment")),
                }
            }
            continue;
        }
        if depth > 0 && bytes[i] == b'}' && braces == 0 {
            break;
        }
        if bytes[i] == b'{' {
            braces += 1;
        } else if bytes[i] == b'}' {
            braces = braces.saturating_sub(1);
        }
        match bytes[i] {
            b'<' if xquery && direct::starts(rest, &out, &mut no_pi_end) => {
                let (node, end) = direct::scan(source, i, depth + 1, constructors)?;
                constructors.insert(i, node);
                i = end;
            }
            b'?' if rest.starts_with("??") => {
                return Err(error("deep lookup is not valid XPath or XQuery 3.1 syntax"));
            }
            _ if ["::", "..", "=>", "<=", ">=", "!=", "<<", ">>", "||"]
                .iter()
                .any(|op| rest.starts_with(op)) =>
            {
                i += 2
            }
            _ if rest.starts_with("Q{")
                || rest.strip_prefix("*:").is_some_and(|s| {
                    s.starts_with(|c: char| ncname(c.encode_utf8(&mut [0; MAX_UTF8_CHAR_LEN])))
                }) =>
            {
                if rest.starts_with("Q{") {
                    let close = rest
                        .find('}')
                        .ok_or_else(|| error("unclosed URI in expanded name"))?;
                    if rest[2..close].contains('{') {
                        return Err(error("invalid expanded name"));
                    }
                    i += close + 1;
                } else {
                    i += 2;
                }
                let local = i;
                for c in source[local..].chars() {
                    if c.is_ascii() && !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                    {
                        break;
                    }
                    i += c.len_utf8();
                }
                if rest.starts_with("Q{") && bytes.get(local) == Some(&b'*') {
                    i += 1;
                } else if !ncname(&source[local..i]) {
                    return Err(error("expected local name"));
                }
            }
            b'?' | b'!' | b'[' | b']' | b'<' | b'>' | b'=' | b'*' | b'|' => i += 1,
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            quote @ (b'\'' | b'"') => {
                i += 1;
                loop {
                    if i == bytes.len() {
                        return Err(error("unterminated string"));
                    }
                    i += 1;
                    if bytes[i - 1] == quote {
                        if bytes.get(i) != Some(&quote) {
                            break;
                        }
                        i += 1;
                    }
                }
            }
            b'/' if rest.starts_with("//") => i += 2,
            b':' if rest.starts_with(":=") => i += 2,
            b':' => i += 1,
            b'0'..=b'9' | b'.'
                if bytes[i] != b'.' || bytes.get(i + 1).is_some_and(u8::is_ascii_digit) =>
            {
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'.') {
                    i += 1;
                    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                    }
                }
                if matches!(bytes.get(i), Some(b'e' | b'E')) {
                    i += 1;
                    if matches!(bytes.get(i), Some(b'+' | b'-')) {
                        i += 1;
                    }
                    let digits = i;
                    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                    }
                    if i == digits {
                        return Err(error("expected exponent digits"));
                    }
                }
                if source[i..]
                    .chars()
                    .next()
                    .is_some_and(|c| ncname(c.encode_utf8(&mut [0; MAX_UTF8_CHAR_LEN])))
                {
                    return Err(Error::new(
                        source,
                        i,
                        XPST0003,
                        "missing separator after numeric literal",
                    ));
                }
            }
            b'{' | b'}' | b'#' | b'(' | b')' | b',' | b'$' | b'.' | b'/' | b'@' | b';' | b'-'
            | b'+' | b'%' => i += 1,
            _ => {
                // Lookup keys are NCNames. In map{$m?a:true()} the colon
                // separates the key and value even without whitespace.
                let lookup = out.last().is_some_and(|token| token.text == "?");
                for c in rest.chars() {
                    // A QName consumes at most one colon. In map{a:b:c}
                    // the next colon separates the key from its value.
                    if c == ':' && (lookup || source[start..i].contains(':')) {
                        break;
                    }
                    if c.is_ascii()
                        && !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
                    {
                        break;
                    }
                    // A colon before a map value is not part of the key's QName.
                    if c == ':'
                        && !source[i + 1..].chars().next().is_some_and(|next| {
                            next == '*' || ncname(next.encode_utf8(&mut [0; MAX_UTF8_CHAR_LEN]))
                        })
                    {
                        break;
                    }
                    i += c.len_utf8();
                }
                if source[start..i].ends_with(':') && bytes.get(i) == Some(&b'*') {
                    i += 1;
                }
                let name = &source[start..i];
                if !name.split_once(':').map_or_else(
                    || ncname(name),
                    |(p, l)| ncname(p) && (ncname(l) || l == "*"),
                ) {
                    return Err(Error::at(
                        source,
                        start,
                        "invalid name or unsupported token",
                    ));
                }
            }
        }
        out.push(Token {
            text: &source[start..i],
            start,
        });
    }
    if depth > 0 && i == bytes.len() {
        return Err(Error::new(
            source,
            i,
            XPST0003,
            "unterminated enclosed expression",
        ));
    }
    out.push(Token { text: "", start: i });
    Ok(out)
}
