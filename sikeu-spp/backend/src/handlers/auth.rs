//! ============================================================================
//! SIKEU-SPP | Handler Autentikasi (login, me, ganti password, logout)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ============================================================================

use crate::auth::create_token;
use crate::error::{AppError, AppResult, ApiResponse};
use crate::middleware::{AppState, AuthUser};
use axum::extract::State;
use axum::Json;
use bcrypt::{check, hash, DEFAULT_COST};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------------------
// Rate limiting login (pencegahan brute-force) — in-memory, cukup utk 1 PC.
// Kunci: username. Simpan (jumlah_gagal, waktu_blokir_hingga).
// Aturan: 5x gagal -> blokir 10 menit. Sukses login -> reset.
// ---------------------------------------------------------------------------
type FailMap = HashMap<String, (u32, i64)>;

fn fail_store() -> &'static Mutex<FailMap> {
    static STORE: OnceLock<Mutex<FailMap>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(FailMap::new()))
}

const MAX_FAILS: u32 = 5;
const BLOCK_SECS: i64 = 600; // 10 menit

fn check_blocked(username: &str) -> AppResult<()> {
    let store = fail_store()
        .lock()
        .map_err(|_| AppError::Internal("Login guard rusak".into()))?;
    if let Some((_, until)) = store.get(&username.to_lowercase()) {
        let now = Utc::now().timestamp();
        if *until > now {
            let sisa_menit = (*until - now).div_ceil(60);
            return Err(AppError::Validation(format!(
                "Terlalu banyak percobaan gagal. Coba lagi dalam {sisa_menit} menit."
            )));
        }
    }
    Ok(())
}

fn record_fail(username: &str) {
    if let Ok(mut store) = fail_store().lock() {
        let key = username.to_lowercase();
        let entry = store.entry(key).or_insert((0, 0));
        entry.0 += 1;
        if entry.0 >= MAX_FAILS {
            entry.1 = Utc::now().timestamp() + BLOCK_SECS;
            entry.0 = 0;
            tracing::warn!("Akun '{username}' diblokir sementara akibat gagal login beruntun");
        }
    }
}

fn clear_fails(username: &str) {
    if let Ok(mut store) = fail_store().lock() {
        store.remove(&username.to_lowercase());
    }
}

// ---------------------------------------------------------------------------
// DTO
// ---------------------------------------------------------------------------
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub password_lama: String,
    pub password_baru: String,
}

/// Validasi password minimal: 8 karakter, ada huruf & angka.
pub fn validate_password_strength(pw: &str) -> AppResult<()> {
    if pw.len() < 8 {
        return Err(AppError::Validation(
            "Password baru minimal 8 karakter.".into(),
        ));
    }
    if !pw.chars().any(|c| c.is_ascii_digit()) || !pw.chars().any(|c| c.is_alphabetic()) {
        return Err(AppError::Validation(
            "Password baru harus mengandung huruf DAN angka.".into(),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// POST /api/auth/login
// ---------------------------------------------------------------------------
pub async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> AppResult<ApiResponse<Value>> {
    let username = payload.username.trim().to_string();
    if username.is_empty() || payload.password.is_empty() {
        return Err(AppError::Validation(
            "Username dan password wajib diisi.".into(),
        ));
    }
    check_blocked(&username)?;

    let db = state.db.clone();
    let row = db
        .query_one_json(
            "SELECT id, username, password_hash, nama_lengkap, role, is_active \
             FROM users WHERE username = ?1 COLLATE NOCASE"
                .to_string(),
            vec![username.clone()],
        )
        .await?;

    // Waktu verifikasi bcrypt dibuat konsisten: selalu jalankan check walau
    // user tidak ada (mencegah timing attack sederhana).
    let dummy_hash = "$2b$10$0000000000000000000000000000000000000000000000000000";
    let (uid, stored_hash, nama, role, aktif) = match row {
        Some(u) => (
            u["id"].as_i64().unwrap_or(0),
            u["password_hash"].as_str().unwrap_or(dummy_hash).to_string(),
            u["nama_lengkap"].as_str().unwrap_or("").to_string(),
            u["role"].as_str().unwrap_or("").to_string(),
            u["is_active"].as_i64() == Some(1),
        ),
        None => (0, dummy_hash.to_string(), String::new(), String::new(), false),
    };

    let ok = check(&payload.password, &stored_hash)
        .map_err(|e| AppError::Internal(format!("Verifier bcrypt error: {}", e)))?;

    if !ok || uid == 0 {
        record_fail(&username);
        return Err(AppError::Unauthorized);
    }
    if !aktif {
        return Err(AppError::Forbidden);
    }
    clear_fails(&username);

    let (token, exp) = create_token(
        &state.config.jwt_secret,
        state.config.jwt_expire_hours,
        uid,
        &username,
        &role,
    )?;

    tracing::info!("Login berhasil: {username} (role {role})");

    Ok(ApiResponse(json!({
        "token": token,
        "expires_at": exp,
        "user": {
            "id": uid,
            "username": username,
            "nama_lengkap": nama,
            "role": role,
        }
    })))
}

// ---------------------------------------------------------------------------
// GET /api/auth/me  (verifikasi sesi untuk frontend saat load halaman)
// ---------------------------------------------------------------------------
pub async fn me(State(state): State<AppState>, user: AuthUser) -> AppResult<ApiResponse<Value>> {
    let row = state
        .db
        .query_one_json(
            "SELECT id, username, nama_lengkap, role, no_wa FROM users WHERE id = ?1".to_string(),
            vec![user.id().to_string()],
        )
        .await?
        .ok_or(AppError::Unauthorized)?;

    Ok(ApiResponse(json!({
        "user": row,
        "expires_at": user.claims.exp,
    })))
}

// ---------------------------------------------------------------------------
// PUT /api/auth/password  (ganti password diri sendiri)
// ---------------------------------------------------------------------------
pub async fn change_password(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<ChangePasswordRequest>,
) -> AppResult<axum::response::Response> {
    user.ensure_can_write()?; // kepsek read-only tidak boleh ubah apa pun
    validate_password_strength(&payload.password_baru)?;

    if payload.password_baru == payload.password_lama {
        return Err(AppError::Validation(
            "Password baru tidak boleh sama dengan password lama.".into(),
        ));
    }

    let row = state
        .db
        .query_one_json(
            "SELECT password_hash FROM users WHERE id = ?1".to_string(),
            vec![user.id().to_string()],
        )
        .await?
        .ok_or(AppError::Unauthorized)?;

    let stored = row["password_hash"].as_str().unwrap_or("");
    if !check(&payload.password_lama, stored)
        .map_err(|e| AppError::Internal(format!("Verifier bcrypt error: {}", e)))?
    {
        return Err(AppError::Validation("Password lama salah.".into()));
    }

    let new_hash = hash(&payload.password_baru, DEFAULT_COST)
        .map_err(|e| AppError::Internal(format!("Gagal meng-hash password: {}", e)))?;

    let changed = state
        .db
        .execute_returning_count(
            "UPDATE users SET password_hash = ?1, updated_at = datetime('now','localtime') \
             WHERE id = ?2"
                .to_string(),
            vec![new_hash, user.id().to_string()],
        )
        .await?;

    if changed != 1 {
        return Err(AppError::NotFound {
            entity: "Pengguna".into(),
        });
    }

    tracing::info!("Password diubah oleh user id {}", user.id());
    Ok(crate::error::ok_message(
        "Password berhasil diubah. Silakan login kembali.",
    ))
}

// ---------------------------------------------------------------------------
// POST /api/auth/logout  (stateless JWT: client buang token; endpoint ini
// hanya untuk audit log agar aktivitas tercatat di log server)
// ---------------------------------------------------------------------------
pub async fn logout(user: AuthUser) -> AppResult<axum::response::Response> {
    tracing::info!("Logout: {} (id {})", user.claims.username, user.id());
    Ok(crate::error::ok_message("Anda telah keluar dengan aman."))
}

/// Helper untuk modul lain: buat hash bcrypt cost standar.
pub fn hash_password(plain: &str) -> AppResult<String> {
    hash(plain, DEFAULT_COST)
        .map_err(|e| AppError::Internal(format!("Gagal meng-hash password: {}", e)))
}

/// Umur sesi dalam menit (untuk info UI).
pub fn session_minutes(expire_hours: i64) -> i64 {
    Duration::hours(expire_hours).num_minutes()
}
