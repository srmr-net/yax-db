# Local regexml patches

This directory contains the Rust library sources and README from
[regexml 0.2.2](https://github.com/Paligo/regexml/tree/2d113d8efe426810e076e15e1376bcc1637c9707/regexml),
distributed here under the [Apache License 2.0](LICENSE-APACHE).
The package manifest omits upstream development dependencies. The root
Cargo patch supplies the native query engine with this version.

- `src/op_eol.rs` excludes the position after a trailing LF in multiline
  mode while retaining matches immediately before LF.
- `src/op_capture.rs` updates both backreference bounds together when a
  capture succeeds. A failed repetition preserves the last successful match.
- `src/op_back_reference.rs` treats a nonparticipating group as an empty match.
- `src/regex.rs` makes the matcher lifetime explicit for Rust's lifetime lint.
  It also exposes anchored matching for XML Schema pattern facets and
  numbered captures with zero-length matches for XSLT 3.0.

When upgrading, remove the root patch and workspace exclusion, update
the lockfile and run `cargo test --test regex` and both QT catalogs.
Remove this directory once upstream passes the regression cases.
