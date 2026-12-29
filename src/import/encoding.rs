//! Decode the byte stream before quick-xml tokenizes delimiters. ISO-8859-1
//! maps every byte directly to its code point, including the C1 controls.
use super::{ImportError, Invalid};
use std::io::{self, BufRead, Cursor, Read};
use xmlparser::{Token, Tokenizer};

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Utf8,
    Little,
    Big,
    Latin1,
    Ascii,
}
use Encoding::{Ascii, Big, Latin1, Little, Utf8};

const TRANSCODE_READ_BYTES: usize = 8192;
const TRANSCODE_BUF_BYTES: usize = TRANSCODE_READ_BYTES + 3;
const UTF16_HIGH_SURROGATE_START: u16 = 0xd800;
const UTF16_HIGH_SURROGATE_END: u16 = 0xdbff;
const BOM_PROBE_LEN: u64 = 4;
const UTF8_BOM_LEN: usize = 3;
const XML_DECL_PROBE_LEN: u64 = 6;

fn io_error(e: io::Error) -> ImportError {
    ImportError::Parse(quick_xml::Error::Io(e.into()))
}
fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

struct Transcoded<R> {
    input: R,
    encoding: Encoding,
    output: String,
    pos: usize,
}
impl<R: BufRead> Transcoded<R> {
    fn refill(&mut self) -> io::Result<()> {
        self.output.clear();
        self.pos = 0;
        // Leave room for a partial code unit and a trailing surrogate pair.
        let mut bytes = [0u8; TRANSCODE_BUF_BYTES];
        let mut len = self.input.read(&mut bytes[..TRANSCODE_READ_BYTES])?;
        if len == 0 {
            return Ok(());
        }
        match self.encoding {
            Latin1 => self
                .output
                .extend(bytes[..len].iter().copied().map(char::from)),
            Ascii => {
                let s = std::str::from_utf8(&bytes[..len])
                    .ok()
                    .filter(|s| s.is_ascii())
                    .ok_or_else(|| invalid("non-ASCII character in a US-ASCII document"))?;
                self.output.push_str(s);
            }
            Little | Big => {
                let unit = if self.encoding == Little {
                    u16::from_le_bytes
                } else {
                    u16::from_be_bytes
                };
                let mut complete = |tail: &mut [u8]| -> io::Result<()> {
                    self.input.read_exact(tail).map_err(|e| {
                        if e.kind() == io::ErrorKind::UnexpectedEof {
                            invalid("truncated UTF-16 input")
                        } else {
                            e
                        }
                    })
                };
                if !len.is_multiple_of(2) {
                    complete(&mut bytes[len..len + 1])?;
                    len += 1;
                }
                if (UTF16_HIGH_SURROGATE_START..=UTF16_HIGH_SURROGATE_END)
                    .contains(&unit([bytes[len - 2], bytes[len - 1]]))
                {
                    complete(&mut bytes[len..len + 2])?;
                    len += 2;
                }
                let units = bytes[..len].as_chunks::<2>().0.iter().copied().map(unit);
                for c in char::decode_utf16(units) {
                    self.output
                        .push(c.map_err(|_| invalid("unpaired UTF-16 surrogate"))?);
                }
            }
            Utf8 => unreachable!(),
        }
        Ok(())
    }
}
impl<R: BufRead> BufRead for Transcoded<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.pos == self.output.len() {
            self.refill()?;
        }
        Ok(&self.output.as_bytes()[self.pos..])
    }
    fn consume(&mut self, n: usize) {
        self.pos += n;
    }
}
impl<R: BufRead> Read for Transcoded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}
fn transcode<'a>(input: impl BufRead + 'a, encoding: Encoding) -> Box<dyn BufRead + 'a> {
    if encoding == Utf8 {
        return Box::new(input);
    }
    Box::new(Transcoded {
        input,
        encoding,
        output: String::new(),
        pos: 0,
    })
}

/// Decode text without interpreting XML markup or rewriting its declaration.
/// The caller strips a single leading U+FEFF after decoding.
pub(crate) fn decode_text(bytes: &[u8], label: Option<&str>) -> io::Result<String> {
    let bom = match bytes {
        [0xff, 0xfe, ..] => Some(Little),
        [0xfe, 0xff, ..] => Some(Big),
        _ => None,
    };
    let encoding = match label.map(str::to_ascii_lowercase).as_deref() {
        None => bom.unwrap_or(Utf8),
        Some("utf-8") => Utf8,
        Some("utf-16") => bom.ok_or_else(|| invalid("missing UTF-16 byte order mark"))?,
        Some("utf-16le") => Little,
        Some("utf-16be") => Big,
        Some("iso-8859-1") => Latin1,
        Some("us-ascii" | "ascii") => Ascii,
        _ => return Err(invalid("unsupported text encoding")),
    };
    let mut text = String::new();
    transcode(bytes, encoding).read_to_string(&mut text)?;
    Ok(text)
}

fn prefix(input: &mut impl BufRead, n: u64) -> Result<Vec<u8>, ImportError> {
    let mut bytes = Vec::with_capacity(n as usize);
    input.take(n).read_to_end(&mut bytes).map_err(io_error)?;
    Ok(bytes)
}

pub(super) fn reader<'a>(
    mut input: impl BufRead + 'a,
    unicode: bool,
) -> Result<Box<dyn BufRead + 'a>, ImportError> {
    // Most documents start directly with an ASCII tag. Avoid buffering
    // or splitting their first token when the caller already has it.
    if matches!(
        input.fill_buf().map_err(io_error)?,
        [b'<', b'!' | b':' | b'_' | b'A'..=b'Z' | b'a'..=b'z', ..]
    ) {
        return Ok(Box::new(input));
    }
    let start = prefix(&mut input, BOM_PROBE_LEN)?;
    let (physical, bom) = match start.as_slice() {
        [0, 0, 0xfe, 0xff] | [0xff, 0xfe, 0, 0] | [0, 0, 0, b'<'] | [b'<', 0, 0, 0] => {
            return Err(Invalid("UTF-32 XML is unsupported"));
        }
        [0xef, 0xbb, 0xbf, ..] => (Utf8, UTF8_BOM_LEN),
        [0xfe, 0xff, ..] => (Big, 2),
        [0xff, 0xfe, ..] => (Little, 2),
        // Endian-specific serializer output can omit both the mark and
        // declaration. The first XML markup or whitespace unit distinguishes
        // the byte order because a literal NUL is illegal in UTF-8 XML.
        [0, b'<' | b' ' | b'\t' | b'\r' | b'\n', ..] => (Big, 0),
        [b'<' | b' ' | b'\t' | b'\r' | b'\n', 0, ..] => (Little, 0),
        _ => (Utf8, 0),
    };
    if unicode && physical != Utf8 {
        return Err(Invalid("expected UTF-8 XML string"));
    }
    let mut first = Cursor::new(start);
    first.set_position(bom as u64);
    let mut stream = transcode(first.chain(input), physical);
    let mut header = prefix(&mut stream, XML_DECL_PROBE_LEN)?;
    if header.starts_with(b"\xef\xbb\xbf") {
        return Err(Invalid("multiple XML byte order marks"));
    }
    if header.starts_with(b"<?xml") && matches!(header.get(5), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        stream.read_until(b'>', &mut header).map_err(io_error)?;
        // xmlparser recognizes the declaration by the literal prefix "<?xml ".
        header[5] = b' ';
        let decl = std::str::from_utf8(&header).map_err(|_| Invalid("invalid XML declaration"))?;
        let Some(Ok(Token::Declaration {
            encoding, version, ..
        })) = Tokenizer::from(decl).next()
        else {
            return Err(Invalid("invalid XML declaration"));
        };
        if version.as_str() != "1.0" {
            return Err(Invalid("expected XML 1.0 declaration"));
        }
        if let Some(label) = encoding {
            let declared = match label.as_str().to_ascii_lowercase().as_str() {
                "utf-8" => Utf8,
                "utf-16" if bom == 2 => physical,
                "utf-16" => return Err(Invalid("UTF-16 requires a byte order mark")),
                "utf-16le" => Little,
                "utf-16be" => Big,
                "iso-8859-1" => Latin1,
                "us-ascii" | "ascii" => Ascii,
                _ => return Err(Invalid("unsupported XML encoding")),
            };
            if declared != physical {
                if physical != Utf8
                    || bom != 0
                    || !(declared == Ascii || declared == Latin1 && !unicode)
                {
                    return Err(Invalid("XML encoding declaration conflicts with input"));
                }
                stream = transcode(stream, declared);
            }
            let range = label.range();
            header.splice(range, b"UTF-8".iter().copied());
        }
    }
    Ok(Box::new(Cursor::new(header).chain(stream)))
}

// qual:api
/// Decode XML bytes for APIs that require Unicode text, such as XSD source
/// registration. Normalizes the declared encoding to UTF-8 without parsing
/// the body. Use Document::from_reader for streaming document imports.
pub fn decode_xml(bytes: &[u8]) -> Result<String, ImportError> {
    let mut xml = String::new();
    reader(bytes, false)?
        .read_to_string(&mut xml)
        .map_err(io_error)?;
    Ok(xml)
}
