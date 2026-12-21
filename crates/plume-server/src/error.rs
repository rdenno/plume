//! API error type mapped onto [`plume_core::api::ApiError`] JSON bodies.

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use plume_core::api::{ApiError, SaveRevision};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("missing or invalid API token")]
    Unauthorized,
    #[error("{0}")]
    NotFound(String),
    #[error("this game has no saves")]
    NoSaves,
    #[error("{0}")]
    BadRequest(String),
    #[error("revision header {claimed} does not match bundle revision {actual}")]
    RevisionMismatch { claimed: String, actual: String },
    #[error("the parent revision does not match the server's current head")]
    Conflict(Option<Box<SaveRevision>>),
    #[error("{0}")]
    PayloadTooLarge(String),
    /// A device command cannot make this status change; `409 invalid_state`.
    #[error("{0}")]
    InvalidState(String),
    /// The game is still being unpacked (or unpacking failed); `409 not_ready`.
    #[error("{0}")]
    NotReady(String),
    #[error("internal error")]
    Internal(#[source] anyhow::Error),
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn not_found(what: impl Into<String>) -> Self {
        AppError::NotFound(what.into())
    }
    pub fn bad_request(what: impl Into<String>) -> Self {
        AppError::BadRequest(what.into())
    }

    pub fn status(&self) -> StatusCode {
        match self {
            AppError::Unauthorized => StatusCode::UNAUTHORIZED,
            AppError::NotFound(_) | AppError::NoSaves => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) | AppError::RevisionMismatch { .. } => StatusCode::BAD_REQUEST,
            AppError::Conflict(_) | AppError::NotReady(_) | AppError::InvalidState(_) => {
                StatusCode::CONFLICT
            }
            AppError::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            AppError::Unauthorized => "unauthorized",
            AppError::NotFound(_) => "not_found",
            AppError::NoSaves => "no_saves",
            AppError::BadRequest(_) => "bad_request",
            AppError::RevisionMismatch { .. } => "revision_mismatch",
            AppError::Conflict(_) => "conflict",
            AppError::PayloadTooLarge(_) => "payload_too_large",
            AppError::NotReady(_) => "not_ready",
            AppError::InvalidState(_) => "invalid_state",
            AppError::Internal(_) => "internal",
        }
    }

    pub fn to_api_error(&self) -> ApiError {
        ApiError {
            code: self.code().to_string(),
            message: self.to_string(),
            head: match self {
                AppError::Conflict(Some(head)) => Some((**head).clone()),
                _ => None,
            },
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::Internal(e) = &self {
            tracing::error!(error = %format!("{e:#}"), "internal error");
        }
        let status = self.status();
        let mut resp = (status, Json(self.to_api_error())).into_response();
        if matches!(self, AppError::Unauthorized) {
            resp.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer"),
            );
        }
        resp
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Internal(e.into())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Internal(e.into())
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError::Internal(e)
    }
}

impl From<plume_core::Error> for AppError {
    fn from(e: plume_core::Error) -> Self {
        use plume_core::Error as E;
        match e {
            E::InvalidBundle(_) | E::UnsafePath(_) | E::InvalidMetadata(_) => {
                AppError::BadRequest(e.to_string())
            }
            other => AppError::Internal(other.into()),
        }
    }
}
