//! gordian-core: open multi-gigabyte JSON files instantly and with little memory.
//!
//! The crate is UI-agnostic. A front end opens a [`Document`], wraps it in a
//! [`Session`], and asks for rows, details and search hits.
//!
//! * [`index`] makes one validating pass and records only the large containers.
//! * [`doc`] answers "child k of X" and "node at byte N" lazily from the
//!   memory-mapped bytes.
//! * [`tree`] maps visible row numbers to nodes, in memory proportional to the
//!   number of *expanded* nodes rather than visible rows.
//! * [`search`] scans raw bytes with the regex engine and maps hits to nodes.

pub mod doc;
pub mod index;
pub mod path;
pub mod query;
pub mod scan;
pub mod search;
pub mod session;
pub mod table;
pub mod text;
pub mod tree;

pub use doc::{Child, Cont, Document, Kind, OpenError};
pub use index::{IndexError, IndexOptions};
pub use path::{format_path, PathStyle, Segment};
pub use search::{search, Hit, SearchOptions, SearchSummary};
pub use session::{NodeRef, Session};
