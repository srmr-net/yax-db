use super::{BlobStore, Document, NameDictionary, Storage};
use crate::{BuildError, Node32, NodeTable, Value, ValueKind};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

mod annotations;
mod managed;
pub(crate) use managed::write_atomic;
pub use managed::{CommitError, OutcomeUnknown};

const MAGIC: &[u8; 8] = b"YAXDB\0\x02\0";
const TYPED_MAGIC: &[u8; 8] = b"YAXDB\0\x02\x01";
const HEADER_LEN: usize = 64;
const DIGEST_LEN: usize = 32;
const UUID_LEN: usize = 16;
const MAX_UUID_VERSION: usize = 8;
const U32_BYTES: usize = 4;
const U64_BYTES: usize = 8;
const INLINE_CAPACITY_U32: u32 = Node32::INLINE_CAPACITY as u32;
// A zero declaration count escapes to an extended namespace group.
// Older readers reject that sentinel instead of silently losing XDM scope.
const ISOLATED: u8 = 1;
const DECLARATIONS_ONLY: u8 = 2;

/// Persistent identity and allocation state for one snapshot generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotMetadata {
    pub database_uuid: Uuid,
    pub generation: u64,
    pub next_id: u64,
}

/// A persistent node reference scoped to one database lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeRef {
    pub database_uuid: Uuid,
    pub node_id: u64,
}

#[derive(Debug, Clone)]
pub(super) struct Identity {
    pub(super) metadata: SnapshotMetadata,
    pub(super) positions: HashMap<u64, u32>,
}

impl Identity {
    pub(super) fn new(table: &NodeTable) -> Self {
        let records = table.records();
        Self {
            metadata: SnapshotMetadata {
                database_uuid: Uuid::new_v4(),
                generation: 1,
                next_id: records.len() as u64,
            },
            positions: records
                .iter()
                .enumerate()
                .map(|(pre, node)| (node.id(), pre as u32))
                .collect(),
        }
    }
}

struct DigestWriter<'a, W> {
    out: &'a mut W,
    hash: Sha256,
}

impl<W: Write> Write for DigestWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.out.write(bytes)?;
        self.hash.update(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl Document {
    pub fn metadata(&self) -> SnapshotMetadata {
        self.identity.metadata
    }

    /// Resolve a local ID to its current preorder position.
    pub fn pre_by_id(&self, id: u64) -> Option<usize> {
        self.identity.positions.get(&id).map(|&p| p as usize)
    }

    pub fn node_ref(&self, pre: usize) -> Option<NodeRef> {
        Some(NodeRef {
            database_uuid: self.metadata().database_uuid,
            node_id: self.table.records().get(pre)?.id(),
        })
    }

    /// Foreign databases and missing nodes return None.
    pub fn resolve(&self, reference: NodeRef) -> Option<usize> {
        if reference.database_uuid != self.metadata().database_uuid {
            return None;
        }
        self.pre_by_id(reference.node_id)
    }

    /// Create a snapshot without replacing an existing destination.
    pub fn save_new(&self, path: impl AsRef<Path>) -> io::Result<()> {
        managed::save(self, path.as_ref(), true)
    }

    fn write_snapshot(&self, out: &mut impl Write) -> io::Result<[u8; 32]> {
        let mut writer = DigestWriter {
            out,
            hash: Sha256::new(),
        };
        self.write_body(&mut writer)?;
        let digest = writer.hash.finalize();
        out.write_all(&digest)?;
        Ok(digest.into())
    }
}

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

impl Document {
    /// Save a new snapshot or refresh an identical copy. Reject stale or unrelated data.
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        managed::save(self, path.as_ref(), false)
    }

    fn write_body(&self, out: &mut impl Write) -> io::Result<()> {
        let meta = self.metadata();
        let records = self.table.records();
        let storage = &self.storage;
        out.write_all(if self.annotations.is_some() {
            TYPED_MAGIC
        } else {
            MAGIC
        })?;
        put_count(out, records.len())?;
        put_count(out, storage.names.names.len())?;
        put_count(out, storage.prefixes.len())?;
        out.write_all(&(self.blob_bytes().len() as u64).to_le_bytes())?;
        out.write_all(meta.database_uuid.as_bytes())?;
        out.write_all(&meta.generation.to_le_bytes())?;
        out.write_all(&meta.next_id.to_le_bytes())?;
        put_count(out, storage.declarations.len())?;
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
        for (&pre, bindings) in &storage.declarations {
            put_count(out, pre)?;
            let flags = (u8::from(!self.inherits_namespaces(pre)) * ISOLATED)
                | (u8::from(self.inherits_declarations_only(pre)) * DECLARATIONS_ONLY);
            if flags != 0 {
                put_count(out, 0)?;
                out.write_all(&[flags])?;
            }
            put_count(out, bindings.len())?;
            for (prefix, uri) in bindings {
                put_string(out, prefix)?;
                put_string(out, uri)?;
            }
        }
        if let Some(types) = &self.annotations {
            annotations::write(out, types)?;
        }
        out.write_all(self.blob_bytes())
    }

    /// Read and validate a snapshot before exposing any records.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut pinned = managed::pin(path.as_ref())?;
        let mut data = Vec::new();
        pinned.file.read_to_end(&mut data)?;
        pinned.validated(Self::decode(&data)?)
    }

    fn decode(data: &[u8]) -> io::Result<Self> {
        let Parsed {
            annotations,
            identity,
            mut storage,
            records,
            blobs,
        } = Parsed::read(data)?;
        storage.blobs = BlobStore(blobs.to_owned());
        Self::checked(
            NodeTable::owned(records.to_vec()),
            storage,
            identity,
            annotations,
        )
    }

    // qual:api
    /// Map a snapshot read-only. Records and blob bytes stay file-backed.
    /// Use [Document::open] if other writers may modify the file in place.
    ///
    /// # Safety
    /// The underlying file must not be modified or truncated by any process
    /// from the start of this call until the returned document is dropped.
    /// Replacing the path with a new file via [Document::save] is permitted.
    #[allow(unsafe_code)]
    pub unsafe fn open_mapped(path: impl AsRef<Path>) -> io::Result<Self> {
        let pinned = managed::pin(path.as_ref())?;
        // SAFETY: the caller guarantees immutable file contents for the map's lifetime.
        let map = unsafe { memmap2::Mmap::map(&pinned.file)? };
        let Parsed {
            annotations,
            identity,
            storage,
            records,
            blobs,
        } = Parsed::read(&map)?;
        let count = records.len();
        let blob_end = map.len() - DIGEST_LEN;
        let blob_start = blob_end - blobs.len();
        pinned.validated(Self::checked(
            NodeTable::mapped(Mapping {
                map,
                count,
                blob_end,
                blob_start,
            }),
            storage,
            identity,
            annotations,
        )?)
    }

    #[cfg(test)]
    #[allow(unsafe_code)]
    pub(crate) fn open_mapped_for_test(path: impl AsRef<Path>) -> io::Result<Self> {
        // SAFETY: test fixtures are private to the test and only modified via atomic replacement.
        unsafe { Self::open_mapped(path) }
    }

    fn checked(
        table: NodeTable,
        storage: Storage,
        identity: Identity,
        annotations: Option<Arc<crate::schema::Validated>>,
    ) -> io::Result<Self> {
        let doc = Self {
            tree_order: super::next_tree_order(),
            annotations,
            table,
            storage,
            identity,
        };
        for &pre in doc.storage.prefixes.keys() {
            if !doc.name(pre).is_some_and(|n| !n.uri.is_empty()) {
                return Err(invalid("prefix without namespace"));
            }
        }
        for (&pre, bindings) in &doc.storage.declarations {
            if !matches!(doc.table.records()[pre].kind(), crate::NodeKind::Element(_)) {
                return Err(invalid("invalid namespace owner"));
            }
            let attrs = doc
                .table()
                .attributes(pre)
                .ok_or_else(|| invalid("invalid namespace owner"))?;
            for i in pre..attrs.end {
                let q = doc.name(i).ok_or_else(|| invalid("missing name"))?;
                if (i == pre || !q.prefix.is_empty())
                    && bindings.get(q.prefix).is_some_and(|uri| uri != q.uri)
                {
                    return Err(invalid("conflicting namespace"));
                }
            }
        }
        Ok(doc)
    }
}

#[derive(Debug)]
pub(crate) struct Mapping {
    map: memmap2::Mmap,
    count: usize,
    blob_end: usize,
    blob_start: usize,
}

impl Mapping {
    pub(crate) fn records(&self) -> &[Node32] {
        Node32::validated_records(
            &self.map[HEADER_LEN..]
                .as_chunks::<{ Node32::RECORD_BYTES }>()
                .0[..self.count],
        )
    }
    pub(crate) fn blobs(&self) -> &[u8] {
        &self.map[self.blob_start..self.blob_end]
    }
}

struct Parsed<'a> {
    annotations: Option<Arc<crate::schema::Validated>>,
    identity: Identity,
    storage: Storage,
    records: &'a [Node32],
    blobs: &'a str,
}

impl<'a> Parsed<'a> {
    fn read(data: &'a [u8]) -> io::Result<Self> {
        let typed = data.starts_with(TYPED_MAGIC);
        if !typed && !data.starts_with(MAGIC) {
            return Err(invalid("unknown snapshot format or version"));
        }
        if data.len() < HEADER_LEN + DIGEST_LEN {
            return Err(invalid("truncated snapshot"));
        }
        let (body, digest) = data.split_at(data.len() - DIGEST_LEN);
        if &Sha256::digest(body)[..] != digest {
            return Err(invalid("snapshot SHA-256 mismatch"));
        }
        let mut input = Input(&body[MAGIC.len()..]);
        let count = input.u32()? as usize;
        let names = input.u32()?;
        let prefixes = input.u32()?;
        let blob_len =
            usize::try_from(input.u64()?).map_err(|_| invalid("blob length overflow"))?;
        let mut storage = Storage::default();
        let database_uuid = Uuid::from_bytes(input.take_array::<UUID_LEN>()?);
        let generation = input.u64()?;
        let next_id = input.u64()?;
        if database_uuid.get_variant() != uuid::Variant::RFC4122
            || !(1..=MAX_UUID_VERSION).contains(&database_uuid.get_version_num())
            || generation == 0
            || next_id < count as u64
        {
            return Err(invalid("invalid snapshot metadata"));
        }
        let declarations = input.u32()?;
        let mut identity = Identity {
            metadata: SnapshotMetadata {
                database_uuid,
                generation,
                next_id,
            },
            positions: HashMap::new(),
        };
        let raw = input.take(
            count
                .checked_mul(Node32::RECORD_BYTES)
                .ok_or_else(|| invalid("table length overflow"))?,
        )?;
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
        previous = 0;
        for _ in 0..declarations {
            let pre = input.u32()? as usize;
            let mut n = input.u32()?;
            if pre <= previous || pre >= count {
                return Err(invalid("invalid namespace owner"));
            }
            if n == 0 {
                let flags = input.take(1)?[0];
                if flags == 0 || flags & !(ISOLATED | DECLARATIONS_ONLY) != 0 {
                    return Err(invalid("invalid namespace scope flags"));
                }
                if flags & ISOLATED != 0 {
                    storage.namespace_boundaries.insert(pre);
                }
                if flags & DECLARATIONS_ONLY != 0 {
                    storage.declarations_only.insert(pre);
                }
                n = input.u32()?;
            }
            previous = pre;
            let bindings = storage.declarations.entry(pre).or_default();
            for _ in 0..n {
                let (prefix, uri) = (input.string()?, input.string()?);
                if !super::valid_declaration(prefix, uri)
                    || bindings.insert(prefix.into(), uri.into()).is_some()
                {
                    return Err(invalid("invalid namespace declaration"));
                }
            }
        }
        let extra = input
            .0
            .len()
            .checked_sub(blob_len)
            .ok_or_else(|| invalid("invalid blob length"))?;
        let section = input.take(extra)?;
        let blobs = input.take(blob_len)?;
        if !input.0.is_empty() {
            return Err(invalid("trailing snapshot data"));
        }
        let blobs = utf8(blobs)?;
        let records = raw.as_chunks::<{ Node32::RECORD_BYTES }>().0;
        validate(records, &storage.names, blobs, &mut identity)?;
        let records = Node32::validated_records(records);
        let mut extra = Input(section);
        let annotations = typed
            .then(|| annotations::read(&mut extra, records))
            .transpose()?;
        if !extra.0.is_empty() {
            return Err(invalid("trailing snapshot data"));
        }
        Ok(Self {
            annotations,
            identity,
            storage,
            records,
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
    fn take_array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let (&chunk, rest) = self
            .0
            .split_first_chunk()
            .ok_or_else(|| invalid("truncated snapshot"))?;
        self.0 = rest;
        Ok(chunk)
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take_array::<U32_BYTES>()?))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take_array::<U64_BYTES>()?))
    }
    fn string(&mut self) -> io::Result<&'a str> {
        let len = self.u32()?;
        utf8(self.take(len as usize)?)
    }
}

// Validate canonical bytes in one pass, collecting the ID map as we go.
fn validate(
    records: &[[u8; 32]],
    names: &NameDictionary,
    blobs: &str,
    ids: &mut Identity,
) -> io::Result<()> {
    let count = records.len();
    let mut document = Node32::document();
    document.set_size(count as u32);
    if records.first() != Some(&document.encode()) {
        return Err(invalid("invalid document record"));
    }
    ids.positions.insert(0, 0);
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
        let node_id = Input(&bytes[8..16]).u64()?;
        if node_id >= ids.metadata.next_id || ids.positions.insert(node_id, pre as u32).is_some() {
            return Err(invalid("duplicate or unallocated node ID"));
        }
        let meta = bytes[16];
        let tag = meta & Node32::TAG_MASK;
        if (tag == Node32::TAG_ATTRIBUTE) != (pre < children) {
            return Err(invalid("attribute count or position mismatch"));
        }
        let mut payload = Input(&bytes[17..]);
        let named = || names.resolve(id).ok_or_else(|| invalid("unknown name ID"));
        let kind = match tag {
            Node32::TAG_ELEMENT => {
                let (uri, _) = named()?;
                let size = payload.u32()? as usize;
                if parent == 0 {
                    if has_root {
                        return Err(invalid("multiple roots"));
                    }
                    has_root = true;
                }
                let attrs = u16::from_le_bytes([bytes[21], bytes[22]]);
                if size <= attrs as usize || size > limit - pre {
                    return Err(invalid("invalid subtree size"));
                }
                let mut element = Node32::element(node_id, distance, id, names.namespaces[uri].id);
                element.set_size(size as u32);
                element.set_attribute_count(attrs);
                if element.encode() != *bytes {
                    return Err(invalid("inconsistent element"));
                }
                stack.push((pre, pre + size, pre + 1 + attrs as usize));
                continue;
            }
            Node32::TAG_TEXT if parent != 0 => ValueKind::Text,
            Node32::TAG_ATTRIBUTE => {
                named()?;
                ValueKind::Attribute(id)
            }
            Node32::TAG_COMMENT => ValueKind::Comment,
            Node32::TAG_PI => {
                if !named()?.0.is_empty() {
                    return Err(invalid("namespaced PI target"));
                }
                ValueKind::ProcessingInstruction(id)
            }
            _ => return Err(invalid("invalid node tag")),
        };
        let value = if meta & Node32::INLINE != 0 {
            Value::Inline(utf8(payload.take((meta >> Node32::INLINE_LEN_SHIFT) as usize)?)?)
        } else {
            let offset = payload.u64()?;
            let byte_len = payload.u32()?;
            if offset != blob_end
                || byte_len <= INLINE_CAPACITY_U32
                || byte_len as usize > blobs.len() - blob_end as usize
                || !blobs.is_char_boundary(blob_end as usize + byte_len as usize)
            {
                return Err(invalid("invalid blob span"));
            }
            blob_end += u64::from(byte_len);
            Value::External { offset, byte_len }
        };
        let expected =
            Node32::new(node_id, distance, kind, value).ok_or_else(|| invalid("invalid value"))?;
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
        let root = HEADER_LEN + 32;
        let attr = root + 32;
        let text = attr + 32;
        for index in [
            0,
            6,
            8,
            12,
            16,
            20,
            HEADER_LEN,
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
