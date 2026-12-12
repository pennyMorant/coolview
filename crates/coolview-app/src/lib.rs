//! Application orchestration layer for Coolview:
//! multi-tier sampling scheduler, unified `AppHub`, XDG settings,
//! Unix socket single-instance IPC, and read-only MCP stdio server.

use coolview_core::error::CoreError;
use thiserror::Error;

pub mod history_storage;
pub mod hub;
pub mod mcp;
pub mod scheduler;
pub mod settings;
pub mod single_instance;

pub type AppResult<T> = Result<T, AppError>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Core(#[from] CoreError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("configuration error: {0}")]
    Config(String),
}

pub use history_storage::{DEFAULT_HISTORY_MAX_AGE_SECS, HistoryPersistence};
pub use hub::{AppHub, ServiceAction};
pub use mcp::{handle_mcp_request, run_mcp_stdio_server};
pub use scheduler::ActivePage;
pub use settings::AppSettings;
pub use single_instance::{socket_path, spawn_toggle_listener, try_send_toggle};
