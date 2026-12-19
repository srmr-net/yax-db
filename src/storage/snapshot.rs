use super::{BlobStore, Document, NameDictionary, Storage};
use crate::{BuildError, Node32, NodeTable, Value, ValueKind};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"YAXDB\0\x01\0";

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn structure(e: BuildError) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid snapshot: {e:?}"),
    )
}

fn put_count(out: &mut impl Write, count: usize) -> io::Result<()> {
    let n = u32::try_from(count).map_err(|_| invalid("field exceeds u32"))?;
    out.write_all(&n.to_le_bytes())
}

fn put_string(out: &mut impl Write, s: &str) -> io::Result<()> {
    put_count(out, s.len())?;
    out.write_all(s.as_bytes())
}

pub(crate) fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    static NEXT_TEMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a file name",
        ));
    }
    let mut temp = path.to_owned();
    let file = loop {
        temp.set_file_name(format!(
            ".yax-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        if temp == path {
            continue;
        }
        match File::create_new(&temp) {
            Ok(file) => break file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

impl Document {
    /// Write a complete snapshot, replacing the destination only after syncing the file.
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        write_atomic(path.as_ref(), |out| self.write_snapshot(out))
    }

    fn write_snapshot(&self, out: &mut impl Write) -> io::Result<()> {
        let records = self.table.records();
        let storage = &self.storage;
        out.write_all(MAGIC)?;
        put_count(out, records.len())?;
        put_count(out, storage.names.names.len())?;
        put_count(out, storage.prefixes.len())?;
        out.write_all(&(self.blob_bytes().len() as u64).to_le_bytes())?;
        for record in records {
            out.write_all(&record.encode())?;
        }
        for (uri, local) in &storage.names.names {
            put_string(out, uri)?;
            put_string(out, local)?;
        }
        let mut prefixes: Vec<_> = storage.prefixes.iter().collect();
        prefixes.sort_unstable_by_key(|(pre, _)| **pre);
        for (&pre, prefix) in prefixes {
            put_count(out, pre)?;
            put_string(out, prefix)?;
        }
        out.write_all(self.blob_bytes())
    }

    /// Read and validate a version 1 snapshot before exposing any records.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::decode(&fs::read(path)?)
    }

    fn decode(data: &[u8]) -> io::Result<Self> {
        let Parsed {
            mut storage,
            records,
            blobs,
        } = Parsed::read(data)?;
        storage.blobs = BlobStore(blobs.to_owned());
        Self::checked(NodeTable::owned(records.to_vec()), storage)
    }

    /// Map a v1 snapshot read-only. Records and blob bytes stay file-backed.
    /// Use [Document::open] if other writers may modify the file in place.
    ///
    /// # Safety
    /// The underlying file must not be modified or truncated by any process
    /// from the start of this call until the returned document is dropped.
    /// Replacing the path with a new file via [Document::save] is permitted.
    #[allow(unsafe_code)]
    pub unsafe fn open_mapped(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("expected a regular file"));
        }
        // SAFETY: the caller guarantees immutable file contents for the map's lifetime.
        let map = unsafe { memmap2::Mmap::map(&file)? };
        let Parsed {
            storage,
            records,
            blobs,
        } = Parsed::read(&map)?;
        let count = records.len();
        let blob_start = map.len() - blobs.len();
        Self::checked(
            NodeTable::mapped(Mapping {
                map,
                count,
                blob_start,
            }),
            storage,
        )
    }

    fn checked(table: NodeTable, storage: Storage) -> io::Result<Self> {
        let doc = Self { table, storage };
        for &pre in doc.storage.prefixes.keys() {
            if !doc.name(pre).is_some_and(|n| !n.uri.is_empty()) {
                return Err(invalid("prefix without namespace"));
            }
        }
        Ok(doc)
    }
}

#[derive(Debug)]
pub(crate) struct Mapping {
    map: memmap2::Mmap,
    count: usize,
    blob_start: usize,
}

impl Mapping {
    pub(crate) fn records(&self) -> &[Node32] {
        Node32::validated_records(&self.map[28..].as_chunks::<32>().0[..self.count])
    }
    pub(crate) fn blobs(&self) -> &[u8] {
        &self.map[self.blob_start..]
    }
}

struct Parsed<'a> {
    storage: Storage,
    records: &'a [Node32],
    blobs: &'a str,
}

impl<'a> Parsed<'a> {
    fn read(data: &'a [u8]) -> io::Result<Self> {
        let mut input = Input(data);
        if input.take(8)? != MAGIC {
            return Err(invalid("unknown snapshot format or version"));
        }
        let count = input.u32()? as usize;
        let names = input.u32()?;
        let prefixes = input.u32()?;
        let blob_len =
            usize::try_from(input.u64()?).map_err(|_| invalid("blob length overflow"))?;
        let raw = input.take(
            count
                .checked_mul(32)
                .ok_or_else(|| invalid("table length overflow"))?,
        )?;
        let mut storage = Storage::default();
        for index in 0..names {
            let (id, _) = storage
                .names
                .intern(input.string()?, input.string()?)
                .map_err(structure)?;
            if id != index + 1 {
                return Err(invalid("duplicate dictionary name"));
            }
        }
        let mut previous = 0;
        for _ in 0..prefixes {
            let pre = input.u32()? as usize;
            let prefix = input.string()?;
            if pre <= previous || pre >= count || prefix.is_empty() {
                return Err(invalid("invalid prefix entry"));
            }
            previous = pre;
            storage.prefixes.insert(pre, Arc::from(prefix));
        }
        let blobs = input.take(blob_len)?;
        if !input.0.is_empty() {
            return Err(invalid("trailing snapshot data"));
        }
        let blobs = utf8(blobs)?;
        let records = raw.as_chunks::<32>().0;
        validate(records, &storage.names, blobs)?;
        Ok(Self {
            storage,
            records: Node32::validated_records(records),
            blobs,
        })
    }
}

fn utf8(bytes: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| invalid("invalid snapshot UTF-8"))
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        self.0
            .split_off(..n)
            .ok_or_else(|| invalid("truncated snapshot"))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> io::Result<&'a str> {
        let len = self.u32()?;
        utf8(self.take(len as usize)?)
    }
}

// Validate canonical bytes in one pass, keeping only the ancestor stack.
fn validate(records: &[[u8; 32]], names: &NameDictionary, blobs: &str) -> io::Result<()> {
    let count = records.len();
    let mut document = Node32::document();
    document.set_size(count as u32);
    if records.first() != Some(&document.encode()) {
        return Err(invalid("invalid document record"));
    }
    // (parent PRE, exclusive subtree end, first non-attribute position)
    let mut stack = vec![(0, count, 1)];
    let mut has_root = false;
    let mut blob_end = 0;
    for (pre, bytes) in records.iter().enumerate().skip(1) {
        while stack.last().is_some_and(|&(_, end, _)| end == pre) {
            stack.pop();
        }
        let &(parent, limit, children) = stack.last().ok_or_else(|| invalid("missing parent"))?;
        let distance = (pre - parent) as u32;
        let id = Input(&bytes[4..8]).u32()?;
        let meta = bytes[16];
        if (meta & 7 == 3) != (pre < children) {
            return Err(invalid("attribute count or position mismatch"));
        }
        let mut payload = Input(&bytes[17..]);
        let named = || names.resolve(id).ok_or_else(|| invalid("unknown name ID"));
        let kind = match meta & 7 {
            1 => {
                let (uri, _) = named()?;
                let size = payload.u32()? as usize;
                if parent == 0 {
                    if has_root {
                        return Err(invalid("multiple roots"));
                    }
                    has_root = true;
                }
                let attrs = u16::from_le_bytes(bytes[21..23].try_into().unwrap());
                if size <= attrs as usize || size > limit - pre {
                    return Err(invalid("invalid subtree size"));
                }
                let mut element =
                    Node32::element(pre as u64, distance, id, names.namespaces[uri].id);
                element.set_size(size as u32);
                element.set_attribute_count(attrs);
                if element.encode() != *bytes {
                    return Err(invalid("inconsistent element"));
                }
                stack.push((pre, pre + size, pre + 1 + attrs as usize));
                continue;
            }
            2 if parent != 0 => ValueKind::Text,
            3 => {
                named()?;
                ValueKind::Attribute(id)
            }
            4 => ValueKind::Comment,
            5 => {
                if !named()?.0.is_empty() {
                    return Err(invalid("namespaced PI target"));
                }
                ValueKind::ProcessingInstruction(id)
            }
            _ => return Err(invalid("invalid node tag")),
        };
        let value = if meta & 8 != 0 {
            Value::Inline(utf8(payload.take((meta >> 4) as usize)?)?)
        } else {
            let offset = payload.u64()?;
            let byte_len = payload.u32()?;
            if offset != blob_end
                || byte_len <= 15
                || byte_len as usize > blobs.len() - blob_end as usize
                || !blobs.is_char_boundary(blob_end as usize + byte_len as usize)
            {
                return Err(invalid("invalid blob span"));
            }
            blob_end += u64::from(byte_len);
            Value::External { offset, byte_len }
        };
        let expected = Node32::new(pre as u64, distance, kind, value)
            .ok_or_else(|| invalid("invalid value"))?;
        if expected.encode() != *bytes {
            return Err(invalid("inconsistent value"));
        }
    }
    if !has_root || blob_end != blobs.len() as u64 {
        return Err(invalid("missing root or unused blob data"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(xml: &str) -> Vec<u8> {
        let mut data = Vec::new();
        Document::from_xml(xml)
            .unwrap()
            .write_snapshot(&mut data)
            .unwrap();
        data
    }

    #[test]
    fn every_truncation_and_trailing_data_are_rejected() {
        let mut data = snapshot("<p:r xmlns:p='urn:r' a='é'>more than 15 bytes</p:r>");
        for len in 0..data.len() {
            assert!(Document::decode(&data[..len]).is_err(), "length {len}");
        }
        assert!(Document::decode(&data).is_ok());
        data.push(0);
        assert!(Document::decode(&data).is_err());
    }

    #[test]
    fn reject_corrupt_fields() {
        let data = snapshot("<r a='x'>more than 15 bytes</r>");
        let root = 28 + 32;
        let attr = root + 32;
        let text = attr + 32;
        for index in [
            0,
            6,
            8,
            12,
            16,
            20,
            28,
            root,
            root + 4,
            root + 8,
            root + 16,
            root + 17,
            root + 21,
            root + 23,
            attr + 17,
            text + 17,
            text + 25,
            text + 32 + 8,
            data.len() - 1,
        ] {
            let mut bad = data.clone();
            bad[index] = 255;
            assert!(Document::decode(&bad).is_err(), "byte {index}");
        }
    }

    #[test]
    fn deterministic_round_trip() {
        let data = snapshot(
            "<?pi data?><r xmlns:a='u' xmlns:b='u'><a:x b:y='hello'/><!--comment--><b:x>é long external text</b:x></r>",
        );
        let doc = Document::decode(&data).unwrap();
        assert_eq!(doc.name(3).unwrap().prefix, "a");
        assert_eq!(doc.name(4).unwrap().prefix, "b");
        assert_eq!(doc.value(7), Some("é long external text"));
        let mut saved = Vec::new();
        doc.write_snapshot(&mut saved).unwrap();
        assert_eq!(data, saved);
    }
}
