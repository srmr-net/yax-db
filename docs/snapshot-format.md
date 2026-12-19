# YAX-DB snapshot format v1

A snapshot holds one document. Integers are unsigned and little-endian.
All ranges are half-open. Sections follow each other without padding.

## Header

| Bytes | Field |
| --- | --- |
| 0..6 | ASCII YAXDB followed by NUL |
| 6..8 | Version (u16, currently 1) |
| 8..12 | Record count including the document (u32) |
| 12..16 | Expanded name count (u32) |
| 16..20 | Prefix occurrence count (u32) |
| 20..28 | Blob byte length (u64) |

## Records

Each record occupies 32 bytes in preorder. Bytes 0..4 hold parent distance,
4..8 name ID, 8..16 node ID (equal to PRE in v1), 16..17 metadata, and
17..32 payload. Unused fields and padding are zero.

Metadata bits 0..3 select document (0), element (1), text (2), attribute
(3), comment (4), or processing instruction (5). Document and element
payloads start with a u32 inclusive subtree size. Elements then store a
u16 attribute count and u16 namespace ID. Attributes precede children.

For values, bit 3 marks inline storage. Bits 4..8 give the inline byte
length, followed by that many UTF-8 bytes in the payload. Values longer
than 15 bytes use a u64 blob offset and u32 byte length in the payload.

## Names, prefixes, and blobs

Strings in the first two sections use a u32 byte length followed by UTF-8.

1. Each name stores URI and local name strings in ID order starting at 1.
   Nonempty URIs receive consecutive namespace IDs in first-seen order.
   Zero denotes no name or the empty namespace.
2. Each prefix entry stores a u32 PRE followed by a nonempty prefix string.
   Entries are strictly increasing by PRE.
3. External values are concatenated in preorder, without length prefixes,
   gaps, or trailing bytes.

Both readers scan records in preorder and compare each with its expected
encoding. Validation keeps an ancestor stack instead of a second table.
The mapped reader borrows records starting at byte 28. Each integer field
uses a little-endian byte array so the 32-byte record has alignment one.
The blob region remains in the same read-only mapping. Validation rejects invalid structure, spans, UTF-8, and unknown versions.
There is no checksum. Changes that still encode valid data can go undetected.
