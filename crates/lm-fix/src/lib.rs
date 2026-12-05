//! One-click "fix it" for packs that refuse to start because Fabric mods
//! clash. Parses Fabric's error, builds a plan against Modrinth, applies it
//! and can undo it, and can prove the plan on a throwaway copy before it
//! ever touches a real pack.
//!
//! Layering: [`parse`] turns Fabric's text into structured [`parse::Problem`]s.
//! [`plan`] turns those into a [`plan::Plan`] against a [`plan::VersionSource`]
//! (the app wraps `lm_search::Client` to provide one; tests use a fake).
//! [`apply`] carries out a plan's resolvable actions on a mods folder, given
//! already-downloaded bytes (the app does the actual downloading and the
//! `lm_rewind` save point; undoing a fix is just `lm_rewind::Store::restore`
//! on that save point, so this crate doesn't need its own undo). [`testdrive`]
//! proves a plan on a reflinked copy before anything real is touched.

pub mod apply;
pub mod error;
pub mod parse;
pub mod plan;
pub mod testdrive;
pub mod version;

pub use apply::{apply_actions, AppliedChange, ChangeKind};
pub use error::Error;
pub use parse::{distinct_targets, parse_clash, ModRef, ParsedClash, Problem, Requirement};
pub use plan::{build_plan, locate_jar, sha1_file, Action, Plan, RemoteFile, RemoteVersion, ResolvedFile, VersionSource, VersionType};
pub use testdrive::{boot_and_watch, make_copy, BootOutcome, ThrowawayCopy};
