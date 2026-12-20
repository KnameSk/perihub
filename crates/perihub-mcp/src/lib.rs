//! The MCP server foundation for PeriHub.
//!
//! The transport and the MCP tool layer live here, without knowing any device. A backend implements
//! [`DeviceBackend`] and is shared by the standard input transport and the loopback HTTP
//! transport. `perihub-core` implements the backend that talks to PeriHub's device workers, so the
//! MCP server and the window use the same worker threads and never open a device twice.

mod backend;
mod protocol;
mod transport;

pub use backend::{
    ActiveProfile, BatteryInfo, DeviceBackend, DpiInfo, ProfileInfo, ProfileList, SetDpiRequest, SetDpiResult,
    StatusInfo, SwitchResult,
};
pub use protocol::{handle_jsonrpc, tool_definitions};
pub use transport::{HttpServer, serve_http, serve_stdio, serve_streams};

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;

/// The name the server reports in `initialize`.
pub const SERVER_NAME: &str = "perihub-mcp";
/// The version the server reports: the workspace version.
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
