//! Model Context Protocol transport-independent pieces.

pub mod handler;
pub mod protocol;

pub use handler::Server;
pub use protocol::{CallToolResult, Request, Response};
