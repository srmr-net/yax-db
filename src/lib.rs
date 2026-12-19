#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod node;
pub use node::{Node32, NodeKind, Value, ValueKind};
mod table;
pub use table::{BuildError, NodeTable, TableBuilder};
mod storage;
pub use storage::{BlobStore, Document, DocumentBuilder, Name, NameDictionary};
mod import;
pub use import::ImportError;
mod xpath;
pub use xpath::{QueryError, XPath};
