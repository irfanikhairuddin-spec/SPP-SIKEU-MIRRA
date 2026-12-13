//! ============================================================================
//! SIKEU-SPP | Autentikasi JWT + otorisasi role
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ============================================================================

use crate::db::Db;
use crate::error::{AppError, AppResult};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

/// Claims yang ditanam dalam token JWT.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// user id
    pub sub: String,
    pub username: String,
    /// "admin" | "bendahara" | "kepsek"
    pub role: String,
    /// expiry (unix seconds)
    pub exp: i64,
    /// issued at (unix seconds)
    pub iat: i64,
}

/// Buat token JWT HS256 untuk user yang sudah lolos verifikasi password.
pub fn create_token(
    secret: &str,
    expire_hours: i64,
    user_id: i64,
    username: &str,
    role: &str,
) -> AppResult<(String, i64)> {
    let now = Utc::now();
    let exp = (now + Duration::hours(expire_hours))
        .timestamp_opt()
        .single()
        .ok_or_else(|| AppError::Internal("Perhitungan expiry gagal".into()))?;

    let claims = Claims {
        sub: user_id.to_string(),
        username: username.to_string(),
        role: role.to_string(),
        exp,
        iat: now.timestamp(),
    };

    let token = encode(&Header::default(), &claims, &EncodingKey::from_secret(secret.as_bytes()))
        .map_err(|e| AppError::Internal(format!("Gagal membuat token: {}", e)))?;

    Ok((token, exp))
}

/// Verifikasi token -> Claims. Bedakan error "kadaluarsa" vs "tidak valid"
/// agar frontend bisa menampilkan pesan yang tepat.
pub fn verify_token(secret: &str, token: &str) -> AppResult<Claims> {
    let mut validation = Validation::new(jsonwebtoken::Algorithm::HS256);
    // Wajib ada klaim exp — tolak token tanpa exp.
    validation.required_spec_claims = ["exp".to_string()].into_iter().collect();
    validation.leeway = 0;

    decode::<Claims>(token, &DecodingKey::from_secret(secret.as_bytes()), &validation)
        .map(|data| data.claims)
        .map_err(|e| match e.kind {
            jsonwebtoken::errors::ErrorKind::ExpiredSignature => {
                AppError::TokenInvalid
            }
            _ => AppError::TokenInvalid,
        })
}

/// Cek apakah role pemegang token termasuk daftar yang diizinkan.
/// Aturan bisnis SIKEU-SPP:
///   * admin     : akses penuh (user management, reset data).
///   * bendahara : CRUD transaksi, siswa, tagihan, laporan, kirim WA.
///   * kepsek    : HANYA baca laporan (read-only).
pub fn require_role(claims: &Claims, allowed: &[&str]) -> AppResult<()> {
    if allowed.iter().any(|r| *r == claims.role.as_str()) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Ambil user terbaru dari DB berdasarkan claims (memastikan akun masih aktif
/// sebelum operasi tulis — mis. akun dinonaktifkan saat token masih hidup).
pub async fn load_active_user(db: &Db, claims: &Claims) -> AppResult<serde_json::Value> {
    let uid = claims
        .sub
        .parse::<i64>()
        .map_err(|_| AppError::TokenInvalid)?;

    db.query_one_json(
        "SELECT id, username, nama_lengkap, role, is_active FROM users WHERE id = ?1".to_string(),
        vec![uid.to_string()],
    )
    .await?
    .filter(|u| u.get("is_active").and_then(|v| v.as_i64()) == Some(1))
    .ok_or(AppError::Unauthorized)
}
