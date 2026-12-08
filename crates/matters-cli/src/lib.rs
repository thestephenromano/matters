//! The `matters` command. Everything it does goes through the app's
//! automation interface (#203) on the session bus: it never opens the
//! database, and the app checks each call's token and permissions.

pub mod areas;
pub mod bus;
pub mod create;
pub mod mcp;
pub mod organise;
pub mod output;
pub mod plan;
pub mod trash;
