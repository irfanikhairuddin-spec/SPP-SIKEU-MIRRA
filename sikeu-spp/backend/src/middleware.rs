//! ============================================================================
//! SIKEU-SPP | Extractor `AuthUser` — gerbang autentikasi semua endpoint /api
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Handler cukup menulis parameter `user: AuthUser`; Axum otomatis membaca
//! header "Authorization: Bearer <token>", memverifikasi JWT, dan memastikan
//! user masih aktif di DB. Gagal -> JSON 401/403, handler tidak pernah jalan.
//! ============================================================================

use crate::auth::{verify_token, Claims};
use crate::db::Db;
use crate::error::AppError;
use axum::extract::{FromRef, FromRequestParts};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::json;

/// Data yang disuntikkan ke handler setelah token valid.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub claims: Claims,
}

impl AuthUser {
    pub fn id(&self) -> i64 {
        self.claims.sub.parse::<i64>().unwrap_or(0)
    }
    pub fn role(&self) -> &str {
        &self.claims.role
    }
    /// Tolak operasi tulis untuk role read-only (kepsek).
    pub fn ensure_can_write(&self) -> Result<(), AppError> {
        match self.claims.role.as_str() {
            "admin" | "bendahara" => Ok(()),
            _ => Err(AppError::Forbidden),
        }
    }
}

/// State gabungan yang dibagikan ke seluruh router (Arc-clone murah).
#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub config: std::sync::Arc<crate::config::Config>,
}

// Izinkan Axum mengambil bagian state via FromRef.
impl FromRef<AppState> for Db {
    fn from_ref(state: &AppState) -> Db {
        state.db.clone()
    }
}
impl FromRef<AppState> for std::sync::Arc<crate::config::Config> {
    fn from_ref(state: &AppState) -> std::sync::Arc<crate::config::Config> {
        state.config.clone()
    }
}

fn reject(status: StatusCode, code: &str, message: &str) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(json!({ "success": false, "code": code, "message": message })),
    )
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = (StatusCode, Json<serde_json::Value>);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // 1. Ambil header Authorization.
        let header = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                reject(
                    StatusCode::UNAUTHORIZED,
                    "NO_TOKEN",
                    "Sesi tidak ditemukan. Silakan login kembali.",
                )
            })?;

        // 2. Wajib format "Bearer <token>".
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                reject(
                    StatusCode::UNAUTHORIZED,
                    "BAD_HEADER",
                    "Format header Authorization salah (harus 'Bearer <token>').",
                )
            })?;

        // 3. Verifikasi JWT.
        let claims = verify_token(&state.config.jwt_secret, token)
            .map_err(|e| match e {
                AppError::TokenInvalid => reject(
                    StatusCode::UNAUTHORIZED,
                    "TOKEN_INVALID",
                    "Sesi kedaluwarsa atau tidak valid. Silakan login kembali.",
                ),
                other => reject(StatusCode::UNAUTHORIZED, "TOKEN_INVALID", &other.to_string()),
            })?;

        // 4. Pastikan akun masih ada & aktif (mis. dinonaktifkan admin saat
        //    token masih hidup -> akses langsung dicabut).
        let uid = claims
            .sub
            .parse::<i64>()
            .map_err(|_| reject(StatusCode::UNAUTHORIZED, "TOKEN_INVALID", "Klaim token rusak."))?;

        let active: bool = state
            .db
            .query_one_json(
                "SELECT is_active FROM users WHERE id = ?1".to_string(),
                vec![uid.to_string()],
            )
            .await
            .map_err(|_| {
                reject(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DB_ERROR",
                    "Terjadi kesalahan pada sistem.",
                )
            })?
            .and_then(|u| u.get("is_active").and_then(|v| v.as_i64()))
            == Some(1);

        if !active {
            return Err(reject(
                StatusCode::UNAUTHORIZED,
                "ACCOUNT_DISABLED",
                "Akun Anda dinonaktifkan. Hubungi administrator.",
            ));
        }

        Ok(AuthUser { claims })
    }
}

/// Helper kecil untuk membaca header tertentu (dipakai endpoint bot webhook).
pub fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}
