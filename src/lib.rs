#![doc = include_str!("../README.md")]
#![deny(unsafe_code)]

mod node;
pub use node::{Node32, NodeKind, Value, ValueKind};
mod table;
pub use table::{BuildError, NodeTable, TableBuilder};
mod storage;
pub use storage::{BlobStore, Document, DocumentBuilder, Name, NameDictionary};
mod import;
pub use import::{ImportError, decode_xml};
mod xpath;
pub use xpath::{QueryError, XPath};
mod export;
mod index;
pub use index::{NameIndex, NameKind};
mod native;
pub use native::Queries;
pub use storage::batch::{Edit, Error as EditError, New as NewNode};
pub use storage::snapshot::{CommitError, NodeRef, OutcomeUnknown, SnapshotMetadata};
mod atomic;
pub mod query;
pub mod schema;
pub mod xslt;
