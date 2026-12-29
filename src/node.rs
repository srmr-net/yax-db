/// Value-bearing node kinds. Tags follow docs/32-byte-nodes.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Attribute(u32),
    Comment,
    /// Name ID of the target. The value holds the instruction data.
    ProcessingInstruction(u32),
    /// Transient XDM namespace node. Name ID zero denotes the default prefix.
    Namespace(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Element(u32),
    Value(ValueKind),
}

/// A borrowed string or a byte range in the blob store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Inline(&'a str),
    External { offset: u64, byte_len: u32 },
}

/// A fixed-width in-memory record.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Node32 {
    dist: [u8; 4],
    name_id: [u8; 4],
    id: [u8; 8],
    meta: u8,
    payload: [u8; 15],
}

const _: () = assert!(size_of::<Node32>() == 32);

impl Node32 {
    pub const INLINE_CAPACITY: usize = 15;
    pub(crate) const RECORD_BYTES: usize = 32;
    pub(crate) const INLINE: u8 = 1 << 3;
    pub(crate) const INLINE_LEN_SHIFT: u8 = 4;
    pub(crate) const TAG_MASK: u8 = 0x07;
    pub(crate) const TAG_DOCUMENT: u8 = 0;
    pub(crate) const TAG_ELEMENT: u8 = 1;
    pub(crate) const TAG_TEXT: u8 = 2;
    pub(crate) const TAG_ATTRIBUTE: u8 = 3;
    pub(crate) const TAG_COMMENT: u8 = 4;
    pub(crate) const TAG_PI: u8 = 5;
    pub(crate) const TAG_NAMESPACE: u8 = 6;

    /// Returns None if an inline value exceeds 15 UTF-8 bytes.
    pub fn new(id: u64, dist: u32, kind: ValueKind, value: Value<'_>) -> Option<Self> {
        let (mut meta, name_id) = match kind {
            ValueKind::Namespace(id) => (Self::TAG_NAMESPACE, id),
            ValueKind::Text => (Self::TAG_TEXT, 0),
            ValueKind::Attribute(name) => (Self::TAG_ATTRIBUTE, name),
            ValueKind::Comment => (Self::TAG_COMMENT, 0),
            ValueKind::ProcessingInstruction(target) => (Self::TAG_PI, target),
        };
        let mut payload = [0; Self::INLINE_CAPACITY];
        match value {
            Value::Inline(s) => {
                payload.get_mut(..s.len())?.copy_from_slice(s.as_bytes());
                meta |= Self::INLINE | ((s.len() as u8) << Self::INLINE_LEN_SHIFT);
            }
            Value::External { offset, byte_len } => {
                payload[..8].copy_from_slice(&offset.to_le_bytes());
                payload[8..12].copy_from_slice(&byte_len.to_le_bytes());
            }
        }
        Some(Self {
            dist: dist.to_le_bytes(),
            name_id: name_id.to_le_bytes(),
            id: id.to_le_bytes(),
            meta,
            payload,
        })
    }

    // All fields are byte arrays or u8, so every bit pattern is valid and
    // repr(C) has no padding. Only expose records after semantic validation.
    #[allow(unsafe_code)]
    pub(crate) fn validated_records(bytes: &[[u8; 32]]) -> &[Self] {
        const _: () = assert!(align_of::<Node32>() == 1);
        // SAFETY: equal size/alignment, immutable borrow with unchanged lifetime.
        unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast(), bytes.len()) }
    }

    pub(crate) fn encode(&self) -> [u8; Self::RECORD_BYTES] {
        let mut bytes = [0; Self::RECORD_BYTES];
        bytes[..4].copy_from_slice(&self.dist);
        bytes[4..8].copy_from_slice(&self.name_id);
        bytes[8..16].copy_from_slice(&self.id);
        bytes[16] = self.meta;
        bytes[17..].copy_from_slice(&self.payload);
        bytes
    }

    pub(crate) fn set_id(&mut self, id: u64) {
        self.id = id.to_le_bytes();
    }

    pub fn id(&self) -> u64 {
        u64::from_le_bytes(self.id)
    }

    /// Distance to the parent in preorder positions.
    pub fn parent_distance(&self) -> u32 {
        u32::from_le_bytes(self.dist)
    }

    pub(crate) fn document() -> Self {
        Self {
            dist: [0; 4],
            name_id: [0; 4],
            id: [0; 8],
            meta: Self::TAG_DOCUMENT,
            payload: [0; Self::INLINE_CAPACITY],
        }
    }

    pub(crate) fn element(id: u64, dist: u32, name_id: u32, ns: u16) -> Self {
        let mut node = Self {
            dist: dist.to_le_bytes(),
            name_id: name_id.to_le_bytes(),
            id: id.to_le_bytes(),
            meta: Self::TAG_ELEMENT,
            payload: [0; Self::INLINE_CAPACITY],
        };
        node.payload[6..8].copy_from_slice(&ns.to_le_bytes());
        node
    }

    pub fn kind(&self) -> NodeKind {
        NodeKind::Value(match self.meta & Self::TAG_MASK {
            Self::TAG_DOCUMENT => return NodeKind::Document,
            Self::TAG_ELEMENT => return NodeKind::Element(u32::from_le_bytes(self.name_id)),
            Self::TAG_TEXT => ValueKind::Text,
            Self::TAG_ATTRIBUTE => ValueKind::Attribute(u32::from_le_bytes(self.name_id)),
            Self::TAG_COMMENT => ValueKind::Comment,
            Self::TAG_NAMESPACE => ValueKind::Namespace(u32::from_le_bytes(self.name_id)),
            Self::TAG_PI => ValueKind::ProcessingInstruction(u32::from_le_bytes(self.name_id)),
            _ => unreachable!("private node tag"),
        })
    }

    /// Includes this record, its attributes and all nested records.
    pub fn subtree_size(&self) -> u32 {
        match self.kind() {
            NodeKind::Value(_) => 1,
            _ => u32::from_le_bytes([
                self.payload[0],
                self.payload[1],
                self.payload[2],
                self.payload[3],
            ]),
        }
    }

    pub(crate) fn set_size(&mut self, size: u32) {
        self.payload[..4].copy_from_slice(&size.to_le_bytes());
    }

    pub fn attribute_count(&self) -> u16 {
        if matches!(self.kind(), NodeKind::Element(_)) {
            u16::from_le_bytes([self.payload[4], self.payload[5]])
        } else {
            0
        }
    }

    pub(crate) fn set_attribute_count(&mut self, count: u16) {
        self.payload[4..6].copy_from_slice(&count.to_le_bytes());
    }

    // qual:api
    pub fn namespace_id(&self) -> Option<u16> {
        matches!(self.kind(), NodeKind::Element(_))
            .then(|| u16::from_le_bytes([self.payload[6], self.payload[7]]))
    }

    pub fn value(&self) -> Option<Value<'_>> {
        if !matches!(self.kind(), NodeKind::Value(_)) {
            return None;
        }
        Some(if self.meta & Self::INLINE != 0 {
            let bytes = &self.payload[..usize::from(self.meta >> Self::INLINE_LEN_SHIFT)];
            Value::Inline(std::str::from_utf8(bytes).expect("constructed from str"))
        } else {
            Value::External {
                offset: u64::from_le_bytes([
                    self.payload[0],
                    self.payload[1],
                    self.payload[2],
                    self.payload[3],
                    self.payload[4],
                    self.payload[5],
                    self.payload[6],
                    self.payload[7],
                ]),
                byte_len: u32::from_le_bytes([
                    self.payload[8],
                    self.payload[9],
                    self.payload[10],
                    self.payload[11],
                ]),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_limit_counts_utf8_bytes() {
        for s in ["", "123456789012345", "1234567890123é"] {
            let node = Node32::new(42, 2, ValueKind::Text, Value::Inline(s)).unwrap();
            assert_eq!(node.value(), Some(Value::Inline(s)));
            assert_eq!(node.kind(), NodeKind::Value(ValueKind::Text));
            assert_eq!((node.id(), node.parent_distance()), (42, 2));
        }
        for s in ["1234567890123456", "12345678901234é"] {
            assert!(Node32::new(42, 2, ValueKind::Text, Value::Inline(s)).is_none());
        }
    }

    #[test]
    fn external_spans_preserve_width_and_byte_order() {
        let value = Value::External {
            offset: 0x0807060504030201,
            byte_len: 0x0c0b0a09,
        };
        for kind in [ValueKind::Comment, ValueKind::Attribute(u32::MAX)] {
            let node = Node32::new(u64::MAX, 1, kind, value).unwrap();
            assert_eq!(node.kind(), NodeKind::Value(kind));
            assert_eq!(node.value(), Some(value));
            assert_eq!(
                &node.payload[..12],
                &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
            );
        }
    }
}
