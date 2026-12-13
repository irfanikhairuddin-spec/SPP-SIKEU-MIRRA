//! ============================================================================
//! SIKEU-SPP | Router API + Endpoint Bot-Webhook (internal, API-key protected)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ============================================================================

use crate::bot_client::BotClient;
use crate::error::{AppError, AppResult, ApiResponse};
use crate::handlers::keuangan;
use crate::handlers::master;
use crate::middleware::{header_str, AppState, AuthUser};
use axum::extract::{Query, State};
use axum::routing::{delete, get, post, put};
use axum::{http::StatusCode, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// Bangun seluruh router /api. Frontend statis dipasang terpisah di main.rs.
pub fn build_router(state: AppState, bot: Arc<BotClient>) -> Router<AppState> {
    Router::new()
        // ---- AUTH ----
        .route("/api/auth/login", post(crate::handlers::auth::login))
        .route("/api/auth/me", get(crate::handlers::auth::me))
        .route("/api/auth/password", put(crate::handlers::auth::change_password))
        .route("/api/auth/logout", post(crate::handlers::auth::logout))
        // ---- USERS ----
        .route("/api/users", get(master::list_users).post(master::create_user))
        .route("/api/users/{id}", put(master::update_user).delete(master::delete_user))
        .route("/api/users/{id}/reset-password", post(crate::handlers::auth::reset_password))
        // ---- KELAS ----
        .route("/api/kelas", get(master::list_kelas).post(master::create_kelas))
        .route("/api/kelas/{id}", put(master::update_kelas).delete(master::delete_kelas))
        // ---- SISWA ----
        .route("/api/students", get(master::list_students).post(master::create_student))
        .route("/api/students/{id}", put(master::update_student).delete(master::delete_student))
        // ---- WALI / ORTU ----
        .route("/api/parents", get(master::list_parents).post(master::upsert_parent))
        .route("/api/parents/{id}", delete(master::delete_parent))
        // ---- JENIS TAGIHAN ----
        .route("/api/billing-types", get(master::list_billing_types).post(master::create_billing_type))
        .route("/api/billing-types/{id}", put(master::update_billing_type).delete(master::delete_billing_type))
        // ---- TAGIHAN & KEUANGAN ----
        .route("/api/billings", get(keuangan::list_billings))
        .route("/api/billings/generate", post(keuangan::generate_billings))
        .route("/api/payments", post(keuangan::record_payment))
        .route("/api/payments/{trx_id}/bukti", post(keuangan::upload_bukti))
        .route("/api/bukti/{nama}", get(keuangan::get_bukti))
        .route("/api/transactions", get(keuangan::list_transactions))
        .route("/api/expenses", post(keuangan::create_expense))
        .route("/api/expenses/{id}", delete(keuangan::delete_expense))
        // ---- LAPORAN ----
        .route("/api/dashboard", get(crate::handlers::laporan::dashboard))
        .route("/api/laporan/tahunan", get(crate::handlers::laporan::laporan_tahunan))
        .route("/api/laporan/tunggakan", get(crate::handlers::laporan::laporan_tunggakan))
        .route("/api/laporan/jurnal", get(crate::handlers::laporan::jurnal_kas))
        // ---- BOT STATUS & BROADCAST ----
        .route("/api/bot/status", get(bot_status))
        .route("/api/bot/broadcast", post(bot_broadcast))
        .with_state(state)
        // Data pembantu untuk UI form (dropdown) — tetap butuh login.
        .fallback(api_not_found)
        .layer(axum::Extension(bot))
}

async fn api_not_found() -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "success": false,
            "code": "ENDPOINT_NOT_FOUND",
            "message": "Endpoint API tidak dikenal."
        })),
    )
}

// ===========================================================================
// GET /api/bot/status  — badge "Bot aktif/mati" di header UI
// ===========================================================================
async fn bot_status(
    _user: AuthUser,
    axum::Extension(bot): axum::Extension<Arc<BotClient>>,
) -> AppResult<ApiResponse<Value>> {
    let hidup = bot.is_alive().await;
    Ok(ApiResponse(json!({
        "online": hidup,
        "catatan": if hidup {
            "Bot WhatsApp siap mengirim pesan."
        } else {
            "Bot tidak berjalan. Jalankan sikeu-bot.exe atau minta administrator."
        }
    })))
}

// ===========================================================================
// POST /api/bot/broadcast — kirim pengingat ke banyak wali sekaligus.
// Body: { "items": [ {"tujuan":"628...","pesan":"..."} , ... ], "jeda_ms": 1500 }
// Batas: 100 nomor/panggilan (hindari blokir WA & RAM menumpuk).
// Hasil per nomor dikembalikan; kegagalan satu nomor tidak menghentikan sisanya.
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct BroadcastItem {
    pub tujuan: String,
    pub pesan: String,
}

#[derive(Debug, Deserialize)]
pub struct BroadcastRequest {
    pub items: Vec<BroadcastItem>,
    pub jeda_ms: Option<u64>,
}

async fn bot_broadcast(
    user: AuthUser,
    axum::Extension(bot): axum::Extension<Arc<BotClient>>,
    Json(req): Json<BroadcastRequest>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    if req.items.is_empty() {
        return Err(AppError::Validation("Daftar tujuan kosong.".into()));
    }
    if req.items.len() > 100 {
        return Err(AppError::Validation(
            "Maksimal 100 nomor per pengiriman. Pecah menjadi beberapa tahap.".into(),
        ));
    }
    let jeda = req.jeda_ms.unwrap_or(1500).clamp(500, 10_000);

    // Normalisasi semua nomor SEBELUM menyentuh bot (hemat waktu bila ada salah).
    let mut targets = Vec::with_capacity(req.items.len());
    for it in &req.items {
        let no = master::normalize_wa(&it.tujuan)?;
        targets.push((no, it.pesan.clone()));
    }

    let mut hasil: Vec<Value> = Vec::with_capacity(targets.len());
    let mut sukses = 0usize;

    for (i, (no, pesan)) in targets.iter().enumerate() {
        match bot.send_one(no, pesan).await {
            Ok(_) => {
                sukses += 1;
                hasil.push(json!({ "tujuan": no, "sukses": true }));
            }
            Err(e) => {
                hasil.push(json!({ "tujuan": no, "sukses": false, "error": e.to_string() }));
                tracing::warn!("Broadcast gagal ke {}: {}", no, e);
            }
        }
        // Jeda antar-pesan (anti spam-blokir WhatsApp). Tidak perlu jeda setelah terakhir.
        if i + 1 < targets.len() {
            tokio::time::sleep(std::time::Duration::from_millis(*jeda)).await;
        }
    }

    tracing::info!(
        "Broadcast oleh {}: {}/{} terkirim",
        user.claims.username,
        sukses,
        targets.len()
    );

    Ok(ApiResponse(json!({
        "total": targets.len(),
        "sukses": sukses,
        "gagal": targets.len() - sukses,
        "detail": hasil,
    })))
}

/// Helper untuk modul lain (cadangan) — memastikan config tersedia sebagai Arc.
#[allow(dead_code)]
pub fn config_arc(state: &AppState) -> Arc<crate::config::Config> {
    state.config.clone()
}

/// Query kosong yang diterima endpoint list tanpa filter.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct Empty {}

#[allow(dead_code)]
async fn _unused(q: Query<Empty>) -> Query<Empty> {
    q
}

#[allow(dead_code)]
fn _unused_header() -> Option<String> {
    header_str(&axum::http::HeaderMap::new(), "x")
}
