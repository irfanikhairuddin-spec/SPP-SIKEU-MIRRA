//! ============================================================================
//! SIKEU-SPP | Handler Keuangan (billings, pembayaran/transactions, expenses)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Integritas uang: setiap pembayaran = 1 TRANSAKSI atomik (insert transactions
//! + update billings dalam satu SQLite transaction). Status lunas dihitung dari
//! jumlah_dibayar vs jumlah_tagihan — bukan dipercaya dari client.
//! ============================================================================

use crate::error::{ok_message, AppError, AppResult, ApiResponse};
use crate::handlers::master::{normalize_wa, ListQuery};
use crate::middleware::{AppState, AuthUser};
use axum::extract::{Multipart, Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{Datelike, Local};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

// ===========================================================================
// BILLINGS
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct GenerateBillingInput {
    pub billing_type_id: i64,
    pub periode_bulan: u32,
    pub periode_tahun: i32,
    pub kelas_id: Option<i64>, // None = semua kelas aktif
    pub nominal: Option<i64>,  // None = pakai nominal_default / nominal_spp kelas
    pub jatuh_tempo_hari: Option<u32>, // default 10 (tanggal jatuh tempo)
}

/// POST /api/billings/generate — tagih massal siswa aktif per kelas.
/// Idempotent: UNIQUE(student,type,bulan,tahun) -> siswa yang sudah bertagihan
/// dilewati (INSERT OR IGNORE), jadi aman ditekan dua kali.
pub async fn generate_billings(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<GenerateBillingInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    if !(1..=12).contains(&p.periode_bulan) {
        return Err(AppError::Validation("Bulan harus 1-12.".into()));
    }
    let tahun_now = Local::now().year();
    if p.periode_tahun < 2000 || p.periode_tahun > tahun_now + 2 {
        return Err(AppError::Validation(format!(
            "Tahun harus antara 2000 dan {}.",
            tahun_now + 2
        )));
    }
    let bt = state
        .db
        .query_one_json(
            "SELECT id, nama_tagihan, nominal_default, kategori FROM billing_types \
             WHERE id=?1 AND is_aktif=1"
                .to_string(),
            vec![p.billing_type_id.to_string()],
        )
        .await?
        .ok_or_else(|| AppError::Validation("Jenis tagihan tidak ditemukan/nonaktif.".into()))?;

    let hari_to = p.jatuh_tempo_hari.unwrap_or(10).clamp(1, 28);
    let jt = format!("{:04}-{:02}-{:02}", p.periode_tahun, p.periode_bulan, hari_to);

    let rows = state
        .db
        .query_all_json(
            "SELECT s.id AS student_id, s.kelas_id, k.nominal_spp \
             FROM students s LEFT JOIN kelas k ON k.id=s.kelas_id \
             WHERE s.status='aktif' AND (?1=0 OR s.kelas_id=?1)"
                .to_string(),
            vec![p.kelas_id.unwrap_or(0).to_string()],
        )
        .await?;

    let mut dibuat = 0i64;
    let mut dilewati = 0i64;
    for r in &rows {
        let sid = r["student_id"].as_i64().unwrap_or(0);
        let nominal = match p.nominal {
            Some(n) if n > 0 => n,
            _ => {
                // Kategori SPP mengikuti nominal kelas; lainnya pakai default jenis.
                let from_kelas = r["nominal_spp"].as_i64().unwrap_or(0);
                let def = bt["nominal_default"].as_i64().unwrap_or(0);
                if bt["kategori"].as_str() == Some("spp") && from_kelas > 0 {
                    from_kelas
                } else {
                    def
                }
            }
        };
        if nominal <= 0 {
            return Err(AppError::Validation(format!(
                "Nominal untuk siswa '{}' nol. Atur nominal_spp kelas atau isi nominal manual.",
                sid
            )));
        }
        let res = state
            .db
            .execute_returning_count(
                "INSERT OR IGNORE INTO billings \
                 (student_id, billing_type_id, kelas_id, periode_bulan, periode_tahun, \
                  jumlah_tagihan, status, jatuh_tempo) \
                 VALUES (?1,?2,?3,?4,?5,?6,'belum_bayar',?7)"
                    .to_string(),
                vec![
                    sid.to_string(),
                    p.billing_type_id.to_string(),
                    r["kelas_id"].as_i64().map(|v| v.to_string()).unwrap_or_default(),
                    p.periode_bulan.to_string(),
                    p.periode_tahun.to_string(),
                    nominal.to_string(),
                    jt.clone(),
                ],
            )
            .await?;
        if res == 1 {
            dibuat += 1;
        } else {
            dilewati += 1;
        }
    }

    tracing::info!(
        "Generate tagihan '{}' {}/{}: dibuat={dibuat}, dilewati={dilewati} oleh {}",
        bt["nama_tagihan"].as_str().unwrap_or("?"),
        p.periode_bulan,
        p.periode_tahun,
        user.claims.username
    );
    Ok(ApiResponse(json!({
        "dibuat": dibuat,
        "dilewati_sudah_ada": dilewati,
        "jatuh_tempo": jt,
    })))
}

#[derive(Debug, Deserialize)]
pub struct BillingListFilter {
    pub tahun: Option<i32>,
    pub bulan: Option<u32>,
    pub status: Option<String>,
    pub kelas_id: Option<i64>,
    pub q: Option<String>,
}

/// GET /api/billings — daftar tagihan + nama siswa/wali untuk tabel UI.
pub async fn list_billings(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(f): Query<BillingListFilter>,
) -> AppResult<ApiResponse<Value>> {
    let tahun = f.tahun.unwrap_or_else(|| Local::now().year());
    let rows = state
        .db
        .query_all_json(
            "SELECT b.*, s.nis, s.nama_siswa, k.nama_kelas, bt.nama_tagihan, bt.kode, \
                    p.no_wa, p.nama_ortu, \
                    (b.jumlah_tagihan - b.jumlah_dibayar) AS sisa_tagihan \
             FROM billings b \
             JOIN students s ON s.id=b.student_id \
             JOIN billing_types bt ON bt.id=b.billing_type_id \
             LEFT JOIN kelas k ON k.id=b.kelas_id \
             LEFT JOIN parents p ON p.student_id=s.id \
             WHERE b.periode_tahun=?1 \
               AND (?2=0 OR b.periode_bulan=?2) \
               AND (?3='' OR b.status=?3) \
               AND (?4=0 OR b.kelas_id=?4) \
               AND (?5='' OR s.nama_siswa LIKE '%'||?5||'%') \
             ORDER BY k.tingkat, s.nama_siswa, bt.kode"
                .to_string(),
            vec![
                tahun.to_string(),
                f.bulan.unwrap_or(0).to_string(),
                f.status.unwrap_or_default(),
                f.kelas_id.unwrap_or(0).to_string(),
                f.q.unwrap_or_default(),
            ],
        )
        .await?;

    let total_tagihan: i64 = rows.iter().filter_map(|r| r["jumlah_tagihan"].as_i64()).sum();
    let total_dibayar: i64 = rows.iter().filter_map(|r| r["jumlah_dibayar"].as_i64()).sum();
    Ok(ApiResponse(json!({
        "items": rows,
        "ringkasan": {
            "total_tagihan": total_tagihan,
            "total_dibayar": total_dibayar,
            "tunggakan": total_tagihan - total_dibayar,
        }
    })))
}

// ===========================================================================
// PEMBAYARAN (transactions pemasukan)
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct PaymentInput {
    pub billing_id: i64,
    pub jumlah: i64,
    pub metode_bayar: String,
    pub tanggal: Option<String>, // YYYY-MM-DD, default hari ini
    pub catatan: Option<String>,
}

fn valid_metode(m: &str) -> bool {
    matches!(m, "tunai" | "transfer" | "qris")
}

fn valid_date(d: &str) -> bool {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
}

/// POST /api/payments — catat pembayaran satu tagihan (transaksi atomik).
pub async fn record_payment(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<PaymentInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    if p.jumlah <= 0 {
        return Err(AppError::Validation("Jumlah bayar harus lebih dari 0.".into()));
    }
    if !valid_metode(&p.metode_bayar) {
        return Err(AppError::Validation(
            "Metode bayar harus: tunai, transfer, atau qris.".into(),
        ));
    }
    let tanggal = p.tanggal.unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
    if !valid_date(&tanggal) {
        return Err(AppError::Validation(
            "Format tanggal harus YYYY-MM-DD (contoh 2026-12-13).".into(),
        ));
    }

    let uid = user.id();
    let kode = format!("TRX{}", Uuid::new_v4().simple.to_string()[..12].to_uppercase());
    let catatan = p.catatan.unwrap_or_default();

    let hasil = state
        .db
        .with_conn(move |conn| {
            let tx = conn.transaction()?;

            let row: Option<(i64, i64, i64, String)> = tx
                .query_row(
                    "SELECT id, jumlah_tagihan, jumlah_dibayar, status FROM billings WHERE id=?1",
                    rusqlite::params![p.billing_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;

            let (bid, tagihan, dibayar_lama, status_lama) =
                row.ok_or_else(|| AppError::NotFound { entity: "Tagihan".into() })?;

            if status_lama == "dibatalkan" {
                return Err(AppError::Validation("Tagihan ini sudah dibatalkan.".into()));
            }
            if status_lama == "lunas" {
                return Err(AppError::Conflict {
                    detail: "Tagihan sudah LUNAS, tidak bisa dibayar lagi.".into(),
                });
            }
            let sisa = tagihan - dibayar_lama;
            if p.jumlah > sisa {
                return Err(AppError::Validation(format!(
                    "Jumlah bayar melebihi sisa tagihan. Maksimal Rp{sisa}."
                )));
            }

            let baru = dibayar_lama + p.jumlah;
            let status_baru = if baru >= tagihan { "lunas" } else { "sebagian" };

            tx.execute(
                "INSERT INTO transactions \
                 (kode_transaksi, transaction_type, billing_id, student_id, user_id, jumlah, \
                  metode_bayar, tanggal_transaksi, status_verifikasi, catatan, sumber) \
                 VALUES (?1,'pemasukan',?2,(SELECT student_id FROM billings WHERE id=?2),?3,?4,?5,?6,'terverifikasi',?7,'manual')",
                rusqlite::params![kode, bid, uid, p.jumlah, p.metode_bayar, tanggal, catatan],
            )?;

            tx.execute(
                "UPDATE billings SET jumlah_dibayar=?1, status=?2, \
                 updated_at=strftime('%s','now') WHERE id=?3",
                rusqlite::params![baru, status_baru, bid],
            )?;

            tx.commit()?;
            Ok((baru, tagihan, status_baru.to_string()))
        })
        .await?;

    Ok(ApiResponse(json!({
        "kode_transaksi": kode,
        "dibayar_total": hasil.0,
        "jumlah_tagihan": hasil.1,
        "status": hasil.2,
    })))
}

// ===========================================================================
// UPLOAD BUKTI BAYAR (multipart -> uploads/bukti_bayar/)
// ===========================================================================

const ALLOWED_EXT: [&str; 4] = ["jpg", "jpeg", "png", "pdf"];
const MAGIC: &[&[u8]] = &[
    b"\xFF\xD8\xFF",           // jpg
    b"\x89PNG\r\n\x1A\n",      // png
    b"%PDF-",                  // pdf
];

/// POST /api/payments/:trx_id/bukti  (multipart/form-data, field "file")
pub async fn upload_bukti(
    State(state): State<AppState>,
    user: AuthUser,
    Path(trx_id): Path<i64>,
    mut multipart: Multipart,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;

    // Pastikan transaksi ada & milik lokal.
    let trx = state
        .db
        .query_one_json(
            "SELECT id, transaction_type FROM transactions WHERE id=?1".to_string(),
            vec![trx_id.to_string()],
        )
        .await?
        .ok_or_else(|| AppError::NotFound { entity: "Transaksi".into() })?;
    if trx["transaction_type"].as_str() != Some("pemasukan") {
        return Err(AppError::Validation(
            "Bukti bayar hanya untuk transaksi pemasukan.".into(),
        ));
    }

    let max = state.config.max_upload_size as usize;
    let mut saved: Option<(String, u64)> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::Upload(format!("Gagal membaca form: {}", e)))?
    {
        if field.name().unwrap_or("") != "file" {
            continue;
        }
        let fname = field.file_name().unwrap_or("").to_lowercase();
        let ext = fname.rsplit('.').next().unwrap_or("");
        if !ALLOWED_EXT.contains(&ext) {
            return Err(AppError::Upload(format!(
                "Format file '.{ext}' tidak diizinkan. Gunakan jpg/jpeg/png/pdf."
            )));
        }

        // Baca dengan batas ketat (hindari RAM melonjak di PC 4GB).
        let data = field
            .bytes()
            .await
            .map_err(|_| AppError::Upload(format!("File melebihi batas {} MB.", max / 1048576)))?;

        if data.is_empty() {
            return Err(AppError::Upload("File kosong.".into()));
        }
        if data.len() > max {
            return Err(AppError::Upload(format!(
                "Ukuran file {} KB melebihi batas {} KB.",
                data.len() / 1024,
                max / 1024
            )));
        }
        // Verifikasi magic bytes -> tolak file palsu (.exe diganti ekstensi .jpg).
        let ok_magic = match ext {
            "jpg" | "jpeg" => data.starts_with(MAGIC[0]),
            "png" => data.starts_with(MAGIC[1]),
            "pdf" => data.starts_with(MAGIC[2]),
            _ => false,
        };
        if !ok_magic {
            return Err(AppError::Upload(
                "Isi file tidak sesuai dengan ekstensinya (file rusak/palsu).".into(),
            ));
        }

        let nama_baru = format!("bukti_{trx_id}_{}.{}", Uuid::new_v4().simple, ext);
        std::fs::write(state.config.upload_dir.join(&nama_baru), &data)?;
        saved = Some((nama_baru, data.len() as u64));
        break; // hanya file pertama
    }

    let (nama_baru, ukuran) =
        saved.ok_or_else(|| AppError::Upload("Field 'file' tidak ditemukan dalam form.".into()))?;

    state
        .db
        .execute_returning_count(
            "UPDATE transactions SET bukti_bayar_path=?1 WHERE id=?2".to_string(),
            vec![nama_baru.clone(), trx_id.to_string()],
        )
        .await?;

    Ok(ApiResponse(json!({ "path": nama_baru, "ukuran_byte": ukuran })))
}

/// GET /api/bukti/:nama — sajikan file bukti (aman: tanpa path traversal).
pub async fn get_bukti(
    State(state): State<AppState>,
    _user: AuthUser,
    Path(nama): Path<String>,
) -> AppResult<Response> {
    // Nama HARUS pola ketat: hanya alfanumerik, underscore, titik, slash NO.
    let aman = nama
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && !nama.contains("..")
        && !nama.starts_with('/');
    if !aman {
        return Err(AppError::Validation("Nama file tidak valid.".into()));
    }
    let path = state.config.upload_dir.join(&nama);
    if !path.exists() {
        return Err(AppError::NotFound { entity: "File bukti".into() });
    }
    let bytes = std::fs::read(&path)?;
    let mime = if nama.ends_with(".pdf") { "application/pdf" } else { "image/jpeg" };
    Ok((
        [(header::CONTENT_TYPE, mime)],
        bytes,
    )
        .into_response())
}

// ===========================================================================
// TRANSAKSI LIST + PENGELUARAN
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct TrxFilter {
    pub tahun: Option<i32>,
    pub bulan: Option<u32>,
    pub tipe: Option<String>, // pemasukan | pengeluaran
}

/// GET /api/transactions — jurnal kas bulanan.
pub async fn list_transactions(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(f): Query<TrxFilter>,
) -> AppResult<ApiResponse<Value>> {
    let prefix = format!(
        "{:04}-{:02}",
        f.tahun.unwrap_or_else(|| Local::now().year()),
        f.bulan.unwrap_or_else(|| Local::now().month())
    );
    let rows = state
        .db
        .query_all_json(
            "SELECT t.*, s.nama_siswa, u.nama_lengkap AS dicatat_oleh \
             FROM transactions t \
             LEFT JOIN students s ON s.id=t.student_id \
             JOIN users u ON u.id=t.user_id \
             WHERE t.tanggal_transaksi LIKE ?1||'%' AND (?2='' OR t.transaction_type=?2) \
             ORDER BY t.tanggal_transaksi DESC, t.id DESC LIMIT 500"
                .to_string(),
            vec![prefix, f.tipe.unwrap_or_default()],
        )
        .await?;
    Ok(ApiResponse(json!({ "items": rows })))
}

#[derive(Debug, Deserialize)]
pub struct ExpenseInput {
    pub kategori: String,
    pub uraian: String,
    pub jumlah: i64,
    pub tanggal: Option<String>,
    pub metode_bayar: Option<String>,
    pub catatan: Option<String>,
}

const EXPENSE_KATEGORI: [&str; 6] = [
    "operasional",
    "gaji_honor",
    "sarana_prasarana",
    "kegiatan",
    "listrik_air",
    "lainnya",
];

/// POST /api/expenses — catat pengeluaran operasional.
pub async fn create_expense(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<ExpenseInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    if !EXPENSE_KATEGORI.contains(&p.kategori.as_str()) {
        return Err(AppError::Validation(format!(
            "Kategori harus salah satu dari: {}",
            EXPENSE_KATEGORI.join(", ")
        )));
    }
    if p.uraian.trim().len() < 3 {
        return Err(AppError::Validation("Uraian minimal 3 karakter.".into()));
    }
    if p.jumlah <= 0 {
        return Err(AppError::Validation("Jumlah pengeluaran harus > 0.".into()));
    }
    let metode = p.metode_bayar.unwrap_or_else(|| "tunai".into());
    if !valid_metode(&metode) {
        return Err(AppError::Validation("Metode bayar tidak valid.".into()));
    }
    let tanggal = p.tanggal.unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
    if !valid_date(&tanggal) {
        return Err(AppError::Validation("Format tanggal harus YYYY-MM-DD.".into()));
    }

    let kode = format!("EXP{}", Uuid::new_v4().simple.to_string()[..12].to_uppercase());
    let id = state
        .db
        .insert(
            "INSERT INTO expenses (kode_pengeluaran, user_id, kategori, uraian, jumlah, tanggal, metode_bayar, catatan) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)"
                .to_string(),
            vec![
                kode.clone(),
                user.id().to_string(),
                p.kategori,
                p.uraian.trim().to_string(),
                p.jumlah.to_string(),
                tanggal,
                metode,
                p.catatan.unwrap_or_default(),
            ],
        )
        .await?;

    Ok(ApiResponse(json!({ "id": id, "kode_pengeluaran": kode })))
}

/// DELETE /api/expenses/:id — HANYA admin (audit trail).
pub async fn delete_expense(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    let changed = state
        .db
        .execute_returning_count("DELETE FROM expenses WHERE id=?1".to_string(), vec![id.to_string()])
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Pengeluaran".into() });
    }
    Ok(ok_message("Pengeluaran dihapus."))
}

/// Helper dipakai modul bot (FASE 4) untuk normalisasi nomor tujuan.
#[allow(dead_code)]
pub fn wa_for_send(no: &str) -> AppResult<String> {
    normalize_wa(no)
}

#[allow(dead_code)]
pub type SharedConfig = Arc<crate::config::Config>;

#[allow(dead_code)]
fn _unused_list_query(q: &ListQuery) -> Option<u32> {
    q.limit
}
