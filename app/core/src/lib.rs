//! JXMP Center's core: the catalog, release files, install / uninstall plans, receipts and the console log.
//! No UI and no network here; the app downloads and shows, this crate decides and does.

pub mod archive;
pub mod catalog;
pub mod detect;
pub mod diag;
pub mod elevate;
pub mod log;
pub mod ops;
pub mod places;
pub mod plan;
pub mod receipt;
pub mod release;
pub mod system;
