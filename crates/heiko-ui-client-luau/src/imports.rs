//! Literal module imports shared by the host packer and client loader.

pub use heiko_luau::lex::{ImportSite, editor_import_sites, import_sites};
pub(crate) use heiko_luau::lex::{import_sites_with_parser, new_parser};
