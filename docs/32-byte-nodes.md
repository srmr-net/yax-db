The core trade-off between 16-byte and 32-byte records is **cache-line density vs. pointer chasing**. A 16-byte struct packs 4 nodes per 64-byte CPU cache line for maximum structural scan speed, while a 32-byte struct halves density to 2 nodes per cache line in exchange for 15-byte small-string optimization (SSO), zero `u16` ceilings, and inline blob lengths.

In Rust, the cleanest way to implement either layout without `unsafe` unions or `#[repr(packed)]` unaligned-read hazards is to keep common fields typed and pack variant-specific data into a `u64` or `[u8; N]` byte array.

---

### 1. The 16-Byte Layout (`Node16`)

Every node shares `dist` (parent offset) and `id` (stable identifier). The remaining 8 bytes (`data: u64`) are bit-packed by node kind, with byte 0 always holding the discriminant and flags.

```rust
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Document = 0,
    Element = 1,
    Text = 2,
    Attribute = 3,
    Comment = 4,
    ProcessingInstruction = 5,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Node16 {
    pub dist: u32, // pre - parent_pre
    pub id: u32,   // stable node ID (caps DB at ~4.29B nodes)
    pub data: u64, // variant-specific bit-packed payload
}

// Compile-time layout guarantee
const _: () = assert!(std::mem::size_of::<Node16>() == 16);

```

**Bit layout of `data: u64` (little-endian):**

* **Byte 0 (all variants):** `bits 0..3` = `kind`, `bit 3` = `flag` (`has_ns` for Element, `is_inline` for Leaf), `bits 4..8` = `inline_len` (0–7) or `attr_count` low bits.
* **Element:** `bits 4..9` = `attr_count` (0–30; 31 = overflow), `bits 16..32` = `name_id: u16`, `bits 32..64` = `size: u32`.
* **Text / Comment (Inline, `flag = 1`):** `bytes 1..8` = up to **7 bytes** of inline UTF-8.
* **Text / Comment (External, `flag = 0`):** `bits 16..64` = 48-bit file offset (256 TB max).
* **Attribute (Inline, `flag = 1`):** `bytes 1..3` = `name_id: u16`, `bytes 3..8` = up to **5 bytes** of inline UTF-8.
* **Attribute (External, `flag = 0`):** `bytes 1..3` = `name_id: u16`, `bits 24..64` = 40-bit file offset (1 TB max).

```rust
impl Node16 {
    #[inline]
    pub fn kind(&self) -> NodeKind {
        match (self.data & 0b111) as u8 {
            0 => NodeKind::Document,
            1 => NodeKind::Element,
            2 => NodeKind::Text,
            3 => NodeKind::Attribute,
            4 => NodeKind::Comment,
            _ => NodeKind::ProcessingInstruction,
        }
    }

    #[inline]
    pub fn new_element(dist: u32, id: u32, name_id: u16, size: u32, attrs: u8, has_ns: bool) -> Self {
        let clamped_attrs = attrs.min(31) as u64;
        let data = (NodeKind::Element as u64)
            | ((has_ns as u64) << 3)
            | (clamped_attrs << 4)
            | ((name_id as u64) << 16)
            | ((size as u64) << 32);
        Self { dist, id, data }
    }

    #[inline]
    pub fn new_inline_text(dist: u32, id: u32, s: &str) -> Option<Self> {
        let bytes = s.as_bytes();
        if bytes.len() > 7 {
            return None;
        }
        let mut buf = [0u8; 8];
        buf[0] = (NodeKind::Text as u8) | (1 << 3) | ((bytes.len() as u8) << 4);
        buf[1..1 + bytes.len()].copy_from_slice(bytes);
        Some(Self { dist, id, data: u64::from_le_bytes(buf) })
    }

    #[inline]
    pub fn inline_text_bytes(&self) -> Option<([u8; 7], usize)> {
        let is_inline = (self.data >> 3) & 1 == 1;
        if self.kind() != NodeKind::Text || !is_inline {
            return None;
        }
        let buf = self.data.to_le_bytes();
        let len = (buf[0] >> 4) as usize;
        let mut out = [0u8; 7];
        out[..len].copy_from_slice(&buf[1..1 + len]);
        Some((out, len))
    }
}

```

---

### 2. The 32-Byte Layout (`Node32`)

Doubling the record size eliminates `u16` ceilings, gives `name_id` its own top-level `u32`, upgrades `id` to `u64`, and leaves a clean 15-byte payload for SSO or full 64-bit external offsets *plus* inline byte lengths.

```rust
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Node32 {
    pub dist: u32,        // pre - parent_pre
    pub name_id: u32,     // 4.29B unique names (0 for text/comment)
    pub id: u64,          // 64-bit stable ID (never wraps on heavy updates)
    pub meta: u8,         // bits 0..3: kind | bit 3: flag | bits 4..8: inline_len (0..15)
    pub payload: [u8; 15],
}

const _: () = assert!(std::mem::size_of::<Node32>() == 32);

```

**Byte layout of `payload: [u8; 15]`:**

* **Element:** `0..4` = `size: u32`, `4..6` = `attr_count: u16` (up to 65,535), `6..8` = `ns_id: u16` (inline namespace ID), `8..15` = 7 bytes spare (e.g., XSD type tag or fast hash).
* **Text / Attribute / Comment (Inline, `flag = 1`):** `0..len` = up to **15 bytes** of inline UTF-8 (same capacity for both text and attributes, since `name_id` is outside `payload`).
* **Text / Attribute / Comment (External, `flag = 0`):** `0..8` = `offset: u64`, `8..12` = `byte_len: u32` (enables length checks and exact-size reads without a length prefix in the blob file).

```rust
impl Node32 {
    #[inline]
    pub fn new_inline_value(kind: NodeKind, dist: u32, id: u64, name_id: u32, s: &str) -> Option<Self> {
        let bytes = s.as_bytes();
        if bytes.len() > 15 {
            return None;
        }
        let mut payload = [0u8; 15];
        payload[..bytes.len()].copy_from_slice(bytes);
        let meta = (kind as u8) | (1 << 3) | ((bytes.len() as u8) << 4);
        Some(Self { dist, name_id, id, meta, payload })
    }

    #[inline]
    pub fn inline_str(&self) -> Option<&str> {
        let is_inline = (self.meta >> 3) & 1 == 1;
        if !is_inline {
            return None;
        }
        let len = (self.meta >> 4) as usize;
        // Safety: only valid UTF-8 is written via `new_inline_value`
        std::str::from_utf8(&self.payload[..len]).ok()
    }

    #[inline]
    pub fn external_span(&self) -> Option<(u64, u32)> {
        let is_inline = (self.meta >> 3) & 1 == 1;
        if is_inline {
            return None;
        }
        let offset = u64::from_le_bytes(self.payload[0..8].try_into().unwrap());
        let len = u32::from_le_bytes(self.payload[8..12].try_into().unwrap());
        Some((offset, len))
    }
}

```

Note one subtle ergonomics win in `Node32`: because `payload` is already a `[u8; 15]` field inside the struct, `inline_str(&self)` returns a zero-copy `&str` borrowing directly from the memory-mapped page, whereas `Node16` had to copy 7 bytes out of the `u64` (unless you store `data` as `[u8; 8]` instead of `u64`).

---

### 3. Side-by-Side Comparison

| Dimension | `Node16` (16 bytes) | `Node32` (32 bytes) |
| --- | --- | --- |
| **Nodes per 64B cache line** | **4** | **2** |
| **Table size for 100M nodes** | 1.6 GB | 3.2 GB |
| **Max unique tag/attr names** | 65,535 (`u16`) | 4.29 billion (`u32`) |
| **Stable `id` width** | 32-bit | 64-bit |
| **Inline SSO (Text)** | 7 bytes | **15 bytes** |
| **Inline SSO (Attribute)** | 5 bytes | **15 bytes** |
| **External blob offset** | 40-bit (Attr) / 48-bit (Text) | 64-bit |
| **Blob `byte_len` inline?** | No (requires blob read) | **Yes** (`u32` in node) |
| **Fast-path `attr_count`** | Up to 30 (31 = linear scan) | Up to 65,535 |
| **Namespace storage** | 1-bit flag + side-table | Inline `ns_id: u16` |

---

### Which One Should You Pick?

* **Pick `Node16`** if your workload is dominated by **deep structural traversals** over massive XML trees (e.g., OpenStreetMap, Wikipedia dumps, TEI corpora) where memory bandwidth is the bottleneck and most queries filter by element hierarchy or value indexes rather than scanning raw text.
* **Pick `Node32`** if your XML is **attribute- and data-heavy** (e.g., financial messages, config/telemetry, e-commerce catalogs). A 15-byte SSO cap fits almost every ISO date (`2026-12-14`), boolean, currency code, integer, float, and short ID directly inside the node table—often making `Node32` *faster* than `Node16` in practice because it completely avoids random I/O to the external blob file.

## Implemented preorder layout

The examples above compare alternatives. See `src/node.rs` for the current
API. All multi-byte payload fields use little-endian order. The document
at PRE zero has distance zero and stores its inclusive record count in
payload bytes `0..4`. Elements use the same count, followed by the attribute
count in `4..6` and namespace ID in `6..8`. Processing instructions use tag
5, a target name ID and the same inline or external encoding as text.

Attributes immediately follow their owner and count toward subtree size.
Child and descendant traversal excludes them. The next subtree begins at
`pre + subtree_size`. The builder rejects more than 65,535 attributes per
element or more than `u32::MAX` records including the document.
