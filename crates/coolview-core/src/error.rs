use thiserror::Error;

pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error while reading {context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("parse error in {context}: {message}")]
    Parse { context: String, message: String },

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("process {0} no longer exists or identity changed")]
    ProcessNotFound(u32),

    #[error("unsupported operation on this platform: {0}")]
    Unsupported(String),

    #[error("backend error: {0}")]
    Backend(String),
}
