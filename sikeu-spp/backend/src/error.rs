//! ============================================================================
//! SIKEU-SPP | Penanganan Error Terpusat (Backend Rust / Axum)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! "Mitra orang tua dalam mendidik putra-putri menjadi generasi Qur'ani"
//! ----------------------------------------------------------------------------
//! Semua handler mengembalikan `AppResult<T>`. Error apa pun otomatis diubah
//! menjadi JSON { success:false, error:"...", code:"..." } dengan status HTTP
//! yang benar, sehingga frontend cukup membaca satu format (Toast UI).
//! ============================================================================

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use thiserror::Error;

/// Kategori error aplikasi. `thiserror` menghasilkan Display + source otomatis.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("Konfigurasi tidak valid: {0}")]
    Config(String),

    #[error("Database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("Data tidak ditemukan: {entity}")]
    NotFound { entity: String },

    #[error("Data duplikat: {detail}")]
    Conflict { detail: String },

    #[error("Data input tidak valid: {0}")]
    Validation(String),

    #[error("Kredensial salah")]
    Unauthorized,

    #[error("Token tidak valid atau kedaluwarsa")]
    TokenInvalid,

    #[error("Anda tidak memiliki hak akses untuk fitur ini")]
    Forbidden,

    #[error("Gagal membaca/menulis file: {0}")]
    Io(#[from] std::io::Error),

    #[error("Gagal memproses file upload: {0}")]
    Upload(String),

    #[error("Gagal serialisasi/deserialisasi JSON: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("Gagal menghubungi Bot WhatsApp: {0}")]
    Bot(String),

    #[error("Kesalahan internal sistem: {0}")]
    Internal(String),
}

impl AppError {
    /// Petakan error -> (StatusCode HTTP, kode machine-readable untuk frontend).
    pub fn status_and_code(&self) -> (StatusCode, &'static str) {
        match self {
            AppError::Config(_) => (StatusCode::INTERNAL_SERVER_ERROR, "CONFIG_ERROR"),
            AppError::Db(rusqlite::Error::SqliteFailure(err, _))
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                (StatusCode::CONFLICT, "DB_CONSTRAINT")
            }
            AppError::Db(_) => (StatusCode::INTERNAL_SERVER_ERROR, "DB_ERROR"),
            AppError::NotFound { .. } => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            AppError::Conflict { .. } => (StatusCode::CONFLICT, "DUPLICATE"),
            AppError::Validation(_) => (StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION"),
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED"),
            AppError::TokenInvalid => (StatusCode::UNAUTHORIZED, "TOKEN_INVALID"),
            AppError::Forbidden => (StatusCode::FORBIDDEN, "FORBIDDEN"),
            AppError::Io(_) => (StatusCode::INTERNAL_SERVER_ERROR, "IO_ERROR"),
            AppError::Upload(_) => (StatusCode::BAD_REQUEST, "UPLOAD_ERROR"),
            AppError::Serde(_) => (StatusCode::BAD_REQUEST, "BAD_JSON"),
            AppError::Bot(_) => (StatusCode::BAD_GATEWAY, "BOT_UNREACHABLE"),
            AppError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL"),
        }
    }
}

/// Alias Result agar semua handler ringkas: `-> AppResult<Json<ApiResponse<T>>>`
pub type AppResult<T> = Result<T, AppError>;

/// Bentuk respons ERROR seragam (selalu JSON, tidak pernah HTML polos).
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, code) = self.status_and_code();

        // Log level: 5xx = error (perlu perhatian), 4xx = warn (kesalahan user).
        if status.is_server_error() {
            tracing::error!(code = code, error = %self, "request gagal (5xx)");
        } else {
            tracing::warn!(code = code, error = %self, "request ditolak (4xx)");
        }

        // PENTING: pesan internal database/TLS JANGAN dibocorkan mentah ke client.
        let publik = match &self {
            AppError::Db(_) | AppError::Io(_) | AppError::Internal(_) => {
                "Terjadi kesalahan pada sistem. Silakan hubungi administrator."
                    .to_string()
            }
            other => other.to_string(),
        };

        let body = json!({
            "success": false,
            "message": publik,
            "code": code,
        });

        (status, Json(body)).into_response()
    }
}

/// Bentuk respons SUKSES seragam.
pub struct ApiResponse<T: serde::Serialize>(pub T);

impl<T: serde::Serialize> IntoResponse for ApiResponse<T> {
    fn into_response(self) -> Response {
        let body = json!({
            "success": true,
            "data": self.0,
        });
        (StatusCode::OK, Json(body)).into_response()
    }
}

/// Respons sukses khusus untuk operasi create/update/delete tanpa payload.
pub fn ok_message(message: &str) -> Response {
    (
        StatusCode::OK,
        Json(json!({ "success": true, "message": message })),
    )
        .into_response()
}

/// Konversi error dari reqwest (dipakai modul bot later) tanpa menambah depensi
/// langsung di file ini — dipakai lewat AppError::Bot(String).
impl From<multer::error::Error> for AppError {
    fn from(e: multer::error::Error) -> Self {
        AppError::Upload(e.to_string())
    }
}
