# YAX-DB snapshot format

A snapshot holds one document. Integers are unsigned and little-endian.
All ranges are half-open. Sections follow each other without padding.

## Header

| Bytes | Field |
| --- | --- |
| 0..6 | ASCII YAXDB followed by NUL |
| 6..7 | Format version (u8, must equal 2) |
| 7..8 | Feature flags (u8, bit 0 enables stored annotations) |
| 8..12 | Record count including the document (u32) |
| 12..16 | Expanded name count (u32) |
| 16..20 | Prefix occurrence count (u32) |
| 20..28 | Blob byte length (u64) |
| 28..44 | Database UUID in RFC byte order |
| 44..52 | Generation (u64, at least 1) |
| 52..60 | Next unallocated ID (u64) |
| 60..64 | Number of namespace groups (u32) |

## Records

Each record occupies 32 bytes in preorder. Bytes 0..4 hold parent distance,
4..8 name ID, 8..16 node ID, 16..17 metadata, and
17..32 payload. Unused fields and padding are zero.

Metadata bits 0..3 select document (0), element (1), text (2), attribute
(3), comment (4), or processing instruction (5). Document and element
payloads start with a u32 inclusive subtree size. Elements then store a
u16 attribute count and u16 namespace ID. Attributes precede children.

For values, bit 3 marks inline storage. Bits 4..8 give the inline byte
length, followed by that many UTF-8 bytes in the payload. Values longer
than 15 bytes use a u64 blob offset and u32 byte length in the payload.

## Names, prefixes, and blobs

Strings in the metadata sections use a u32 byte length followed by UTF-8.

1. Each name stores URI and local name strings in ID order starting at 1.
   Nonempty URIs receive consecutive namespace IDs in first-seen order.
   Zero denotes no name or the empty namespace.
2. Each prefix entry stores a u32 PRE followed by a nonempty prefix string.
   Entries are strictly increasing by PRE.
3. Each namespace group begins with the owning element PRE and a u32 count.
   A positive count gives the number of prefix and URI string pairs.
   Zero introduces a scope flags byte followed by the actual u32 pair count,
   which may be zero. Bit 0 isolates the element from inherited namespaces.
   Bit 1 restricts inheritance to declarations. Reject zero flags and unknown
   bits. Older readers reject extended groups. Ordinary groups are unchanged.
   Groups are ordered by increasing PRE. Writers sort prefixes within each
   group. The empty prefix denotes the default namespace and an empty URI
   clears it. Readers reject duplicate prefixes and conflicts with names on
   the same tag. Declarations have no node IDs or attribute slots.
4. Typed snapshots include the annotation section described below.
5. External values are concatenated in preorder, without length prefixes,
   gaps, or trailing bytes.

Earlier snapshots used zero for bytes 60..64 and remain readable. Their
expanded names still supply bindings for used prefixes. Reimport the XML
to recover discarded declarations. Older readers reject snapshots with
nonzero declaration counts.

## Typed snapshots

The untyped header and body remain byte-compatible. Earlier readers reject
the typed marker. Reject unknown flag bits. The annotation section follows
namespace groups and precedes blobs, so the record table still starts at
byte 64. The blob byte count excludes annotations. Both readers decode the
annotations into memory and include them in the snapshot digest.

The section begins with a u32 entry count. Each entry contains

1. A u32 PRE for an element or attribute, in strictly increasing order.
2. A nonempty vector of type names from the most specific type to its
   ancestors. Each vector starts with a u32 item count. Built-ins use local
   names, named user types use expanded names and anonymous types use
   the schema source digest and component position.
3. A flags byte. Bits 0, 1, 2 and 3 indicate nilled, empty content,
   unavailable typed value and present value sequence. Other bits are zero.
4. When bit 3 is set, a u32 count followed by the atomic values. Each
   value stores the built-in type name, its lexical representation and a
   vector of restriction names. For QNames the namespace URI precedes the
   lexical representation. Empty lists and unavailable values are distinct.

No registry, external resource locator or schema code is loaded on open.
Revalidation requires a host-supplied schema.

## Validation

Records start at byte 64. Each integer field uses a little-endian byte
array so records have alignment one. The mapped reader borrows the records
and blob bytes directly. Validation uses an ancestor stack to check subtree
boundaries and parent distances.

The last 32 bytes are the raw SHA-256 digest over every preceding byte.
They are excluded from the blob length. The digest detects accidental
changes. It does not authenticate the file or prove its history.

New databases use a random UUID v4, generation 1, and a next ID equal to
the record count. Readers accept RFC-variant UUID versions 1 through 8.
They verify the digest, header, exact section lengths and canonical records.
Document ID 0 is reserved. All IDs must be unique and below the next ID.
Gaps are valid, and the maximum u64 counter represents exhaustion.
Both readers build the ID-to-PRE map during validation.

See the [transaction design](transaction-design.md) for the planned
allocation rules and commit protocol. Documents remain immutable.
