//! ============================================================================
//! SIKEU-SPP | Handler Master Data (users, kelas, students, parents, billing_types)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Pola seragam: list (paginasi ringan + pencarian), create, update, delete.
//! Semua write dilindungi AuthUser + ensure_can_write (kepsek read-only).
//! Error UNIQUE/CHECK dari SQLite dipetakan AppError -> JSON 409/422 Toast-ready.
//! ============================================================================

use crate::error::{ok_message, AppError, AppResult, ApiResponse};
use crate::handlers::auth::{hash_password, validate_password_strength};
use crate::middleware::{AppState, AuthUser};
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

// ===========================================================================
// Util validasi bersama
// ===========================================================================

fn clean(s: &Option<String>) -> Option<String> {
    s.as_ref().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn req(field: &str, v: &Option<String>) -> AppResult<String> {
    clean(v).ok_or_else(|| AppError::Validation(format!("Field '{field}' wajib diisi.")))
}

fn as_i64(v: &Value, field: &str) -> AppResult<i64> {
    v.as_i64()
        .ok_or_else(|| AppError::Validation(format!("Field '{field}' harus angka bulat.")))
}

/// Normalisasi nomor WA: buang +, spasi, strip; 08xx -> 628xx.
pub fn normalize_wa(input: &str) -> AppResult<String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();
    let out = if let Some(rest) = digits.strip_prefix('0') {
        format!("62{rest}")
    } else if digits.starts_with("08") {
        digits.clone()
    } else if digits.starts_with("62") {
        digits.clone()
    } else {
        return Err(AppError::Validation(
            "Nomor WhatsApp tidak dikenali. Gunakan format 08xx atau 628xx.".into(),
        ));
    };
    if !(10..=14).contains(&out.len()) {
        return Err(AppError::Validation(format!(
            "Nomor WhatsApp harus 10-14 digit (terbaca {} digit): {}",
            out.len(),
            input
        )));
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub q: Option<String>,
    pub page: Option<u32>,
    pub limit: Option<u32>,
    pub status: Option<String>,
    pub kelas_id: Option<String>,
}

const PAGE_MAX: u32 = 200;

fn paging(q: &ListQuery) -> (u32, u32) {
    let limit = q.limit.unwrap_or(50).clamp(1, PAGE_MAX);
    let page = q.page.unwrap_or(1).max(1);
    (limit, (page - 1) * limit)
}

// ===========================================================================
// USERS
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct UserInput {
    pub username: String,
    pub password: Option<String>,
    pub nama_lengkap: String,
    pub role: String,
    pub no_wa: Option<String>,
    pub is_active: Option<i64>,
}

const VALID_ROLES: [&str; 3] = ["admin", "bendahara", "kepsek"];

pub async fn list_users(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<ApiResponse<Value>> {
    let (limit, offset) = paging(&q);
    let like = format!("%{}%", q.q.clone().unwrap_or_default());

    let rows = state
        .db
        .query_all_json(
            "SELECT id, username, nama_lengkap, role, no_wa, is_active, created_at \
             FROM users WHERE (username LIKE ?1 OR nama_lengkap LIKE ?1) \
             ORDER BY id LIMIT ?2 OFFSET ?3"
                .to_string(),
            vec![like, limit.to_string(), offset.to_string()],
        )
        .await?;

    let total: i64 = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS n FROM users WHERE username LIKE ?1 OR nama_lengkap LIKE ?1"
                .to_string(),
            vec![format!("%{}%", q.q.clone().unwrap_or_default())],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);

    Ok(ApiResponse(json!({ "items": rows, "total": total })))
}

pub async fn create_user(
    State(state): State<AppState>,
    user: AuthUser,
    Json(payload): Json<UserInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    // Hanya admin yang boleh membuat akun baru (bendahara tidak).
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }

    let username = payload.username.trim().to_string();
    if username.len() < 3 || username.len() > 50 {
        return Err(AppError::Validation(
            "Username harus 3-50 karakter.".into(),
        ));
    }
    if !VALID_ROLES.contains(&payload.role.as_str()) {
        return Err(AppError::Validation(format!(
            "Role tidak valid. Pilihan: {}",
            VALID_ROLES.join(", ")
        )));
    }
    let password = req("password", &Some(payload.password.clone().unwrap_or_default()))?;
    validate_password_strength(&password)?;
    let hash = hash_password(&password)?;
    let wa = match clean(&payload.no_wa) {
        Some(w) => Some(normalize_wa(&w)?),
        None => None,
    };

    let id = state
        .db
        .insert(
            "INSERT INTO users (username, password_hash, nama_lengkap, role, no_wa, is_active) \
             VALUES (?1,?2,?3,?4,COALESCE(?5,''),COALESCE(?6,1))"
                .to_string(),
            vec![
                username.clone(),
                hash,
                req("nama_lengkap", &Some(payload.nama_lengkap.clone()))?,
                payload.role.clone(),
                wa.unwrap_or_default(),
                payload.is_active.unwrap_or(1).to_string(),
            ],
        )
        .await
        .map_err(dup_as_conflict("Username sudah digunakan oleh akun lain."))?;

    Ok(ApiResponse(json!({ "id": id, "username": username })))
}

pub async fn update_user(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(payload): Json<UserInput>,
) -> AppResult<axum::response::Response> {
    user.ensure_can_write()?;
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    if !VALID_ROLES.contains(&payload.role.as_str()) {
        return Err(AppError::Validation("Role tidak valid.".into()));
    }
    let aktif = payload.is_active.unwrap_or(1);
    // Jaga agar admin tidak mengunci dirinya sendiri.
    if id == user.id() && (aktif == 0 || payload.role != "admin") {
        return Err(AppError::Validation(
            "Anda tidak dapat menurunkan hak/nonaktifkan akun Anda sendiri.".into(),
        ));
    }

    let changed = state
        .db
        .execute_returning_count(
            "UPDATE users SET nama_lengkap=?1, role=?2, no_wa=COALESCE(?3,no_wa), \
             is_active=?4, updated_at=datetime('now','localtime') WHERE id=?5"
                .to_string(),
            vec![
                req("nama_lengkap", &Some(payload.nama_lengkap.clone()))?,
                payload.role,
                match clean(&payload.no_wa) {
                    Some(w) => normalize_wa(&w)?,
                    None => String::new(),
                },
                aktif.to_string(),
                id.to_string(),
            ],
        )
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Pengguna".into() });
    }
    Ok(ok_message("Data pengguna diperbarui."))
}

pub async fn reset_password(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(payload): Json<Value>,
) -> AppResult<axum::response::Response> {
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    let baru = payload
        .get("password_baru")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let baru = req("password_baru", &baru)?;
    validate_password_strength(&baru)?;
    let hash = hash_password(&baru)?;

    let changed = state
        .db
        .execute_returning_count(
            "UPDATE users SET password_hash=?1, updated_at=datetime('now','localtime') WHERE id=?2"
                .to_string(),
            vec![hash, id.to_string()],
        )
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Pengguna".into() });
    }
    tracing::info!("Admin '{}' reset password user id {id}", user.claims.username);
    Ok(ok_message("Password pengguna berhasil direset."))
}

pub async fn delete_user(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<axum::response::Response> {
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    if id == user.id() {
        return Err(AppError::Validation(
            "Tidak bisa menghapus akun yang sedang dipakai login.".into(),
        ));
    }
    // RESTRICT pada transactions.user_id akan gagal bila user punya riwayat ->
    // beri pesan manusiawi, bukan 500.
    let result = state
        .db
        .execute_returning_count("DELETE FROM users WHERE id = ?1".to_string(), vec![id.to_string()])
        .await;

    match result {
        Ok(0) => Err(AppError::NotFound { entity: "Pengguna".into() }),
        Ok(_) => Ok(ok_message("Pengguna dihapus.")),
        Err(AppError::Db(rusqlite::Error::SqliteFailure(_, Some(msg))))
            if msg.contains("FOREIGN KEY") =>
        {
            Err(AppError::Conflict {
                detail: "Akun ini memiliki riwayat transaksi. Nonaktifkan saja (is_active=0)."
                    .into(),
            })
        }
        Err(e) => Err(e),
    }
}

// ===========================================================================
// KELAS
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct KelasInput {
    pub nama_kelas: String,
    pub tingkat: i64,
    pub wali_kelas: Option<String>,
    pub nominal_spp: Option<i64>,
    pub is_aktif: Option<i64>,
}

pub async fn list_kelas(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<ApiResponse<Value>> {
    let rows = state
        .db
        .query_all_json(
            "SELECT k.*, (SELECT COUNT(*) FROM students s WHERE s.kelas_id=k.id AND s.status='aktif') AS jumlah_siswa \
             FROM kelas k WHERE (?1='' OR k.nama_kelas LIKE '%'||?1||'%') ORDER BY k.tingkat, k.nama_kelas"
                .to_string(),
            vec![q.q.unwrap_or_default()],
        )
        .await?;
    Ok(ApiResponse(json!({ "items": rows, "total": rows.len() })))
}

pub async fn create_kelas(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<KelasInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    if !(1..=6).contains(&p.tingkat) {
        return Err(AppError::Validation(
            "Tingkat kelas harus 1 sampai 6 (Madrasah Ibtidaiyah).".into(),
        ));
    }
    if p.nominal_spp.unwrap_or(0) < 0 {
        return Err(AppError::Validation("Nominal SPP tidak boleh negatif.".into()));
    }
    let id = state
        .db
        .insert(
            "INSERT INTO kelas (nama_kelas, tingkat, wali_kelas, nominal_spp, is_aktif) \
             VALUES (?1,?2,?3,?4,COALESCE(?5,1))"
                .to_string(),
            vec![
                req("nama_kelas", &Some(p.nama_kelas))?,
                p.tingkat.to_string(),
                clean(&p.wali_kelas).unwrap_or_default(),
                p.nominal_spp.unwrap_or(0).to_string(),
                p.is_active_or_default(),
            ],
        )
        .await
        .map_err(dup_as_conflict("Nama kelas sudah terdaftar."))?;
    Ok(ApiResponse(json!({ "id": id })))
}

// helper kecil utk default is_aktif -> string
trait AktifDefault {
    fn is_active_or_default(&self) -> String;
}
impl AktifDefault for KelasInput {
    fn is_active_or_default(&self) -> String {
        self.is_aktif.unwrap_or(1).to_string()
    }
}

pub async fn update_kelas(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(p): Json<KelasInput>,
) -> AppResult<axum::response::Response> {
    user.ensure_can_write()?;
    if !(1..=6).contains(&p.tingkat) {
        return Err(AppError::Validation("Tingkat kelas harus 1-6.".into()));
    }
    let changed = state
        .db
        .execute_returning_count(
            "UPDATE kelas SET nama_kelas=?1, tingkat=?2, wali_kelas=?3, nominal_spp=?4, is_aktif=?5 \
             WHERE id=?6"
                .to_string(),
            vec![
                req("nama_kelas", &Some(p.nama_kelas))?,
                p.tingkat.to_string(),
                clean(&p.wali_kelas).unwrap_or_default(),
                p.nominal_spp.unwrap_or(0).max(0).to_string(),
                p.is_active_or_default(),
                id.to_string(),
            ],
        )
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Kelas".into() });
    }
    Ok(ok_message("Data kelas diperbarui."))
}

pub async fn delete_kelas(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<axum::response::Response> {
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    let ada_siswa: i64 = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS n FROM students WHERE kelas_id=?1".to_string(),
            vec![id.to_string()],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);
    if ada_siswa > 0 {
        return Err(AppError::Conflict {
            detail: format!("{ada_siswa} siswa masih terdaftar di kelas ini. Pindahkan dulu."),
        });
    }
    let changed = state
        .db
        .execute_returning_count("DELETE FROM kelas WHERE id=?1".to_string(), vec![id.to_string()])
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Kelas".into() });
    }
    Ok(ok_message("Kelas dihapus."))
}

// ===========================================================================
// STUDENTS
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct StudentInput {
    pub nis: String,
    pub nisn: Option<String>,
    pub nama_siswa: String,
    pub jenis_kelamin: String,
    pub kelas_id: Option<i64>,
    pub status: Option<String>,
    pub catatan: Option<String>,
}

pub async fn list_students(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<ApiResponse<Value>> {
    let (limit, offset) = paging(&q);
    let like = format!("%{}%", q.q.clone().unwrap_or_default());
    let status = q.status.clone().unwrap_or_else(|| "aktif".into());
    let kelas = q.kelas_id.clone().unwrap_or_default();

    let rows = state
        .db
        .query_all_json(
            "SELECT s.*, k.nama_kelas, p.no_wa, p.nama_ortu \
             FROM students s \
             LEFT JOIN kelas k ON k.id = s.kelas_id \
             LEFT JOIN parents p ON p.student_id = s.id \
             WHERE (s.nama_siswa LIKE ?1 OR s.nis LIKE ?1) \
               AND (?2='' OR s.status = ?2) \
               AND (?3='' OR s.kelas_id = ?3) \
             ORDER BY k.tingkat, s.nama_siswa LIMIT ?4 OFFSET ?5"
                .to_string(),
            vec![like, status, kelas, limit.to_string(), offset.to_string()],
        )
        .await?;
    Ok(ApiResponse(json!({ "items": rows })))
}

pub async fn create_student(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<StudentInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    let nis = req("nis", &Some(p.nis))?;
    if nis.len() < 4 || nis.len() > 20 {
        return Err(AppError::Validation("NIS harus 4-20 karakter.".into()));
    }
    if p.jenis_kelamin != "L" && p.jenis_kelamin != "P" {
        return Err(AppError::Validation(
            "Jenis kelamin harus L (laki-laki) atau P (perempuan).".into(),
        ));
    }
    // Validasi kelas benar-benar ada sebelum insert (pesan lebih jelas dari FK).
    if let Some(kid) = p.kelas_id {
        let ada = state
            .db
            .query_one_json("SELECT id FROM kelas WHERE id=?1".to_string(), vec![kid.to_string()])
            .await?;
        if ada.is_none() {
            return Err(AppError::Validation(format!("Kelas id {kid} tidak ditemukan.")));
        }
    }
    let status = p.status.unwrap_or_else(|| "aktif".into());
    if !["aktif", "pindah", "lulus", "keluar"].contains(&status.as_str()) {
        return Err(AppError::Validation("Status siswa tidak valid.".into()));
    }

    let id = state
        .db
        .insert(
            "INSERT INTO students (nis, nisn, nama_siswa, jenis_kelamin, kelas_id, status, catatan) \
             VALUES (?1,?2,?3,?4,?5,?6,?7)"
                .to_string(),
            vec![
                nis.clone(),
                clean(&p.nisn).unwrap_or_default(),
                req("nama_siswa", &Some(p.nama_siswa))?,
                p.jenis_kelamin,
                p.kelas_id.map(|v| v.to_string()).unwrap_or_default(),
                status,
                clean(&p.catatan).unwrap_or_default(),
            ],
        )
        .await
        .map_err(dup_as_conflict("NIS / NISN sudah terdaftar."))?;

    Ok(ApiResponse(json!({ "id": id, "nis": nis })))
}

pub async fn update_student(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(p): Json<StudentInput>,
) -> AppResult<axum::response::Response> {
    user.ensure_can_write()?;
    if p.jenis_kelamin != "L" && p.jenis_kelamin != "P" {
        return Err(AppError::Validation("Jenis kelamin harus L atau P.".into()));
    }
    let changed = state
        .db
        .execute_returning_count(
            "UPDATE students SET nis=?1, nisn=NULLIF(?2,''), nama_siswa=?3, jenis_kelamin=?4, \
             kelas_id=NULLIF(?5,''), status=COALESCE(?6,status), catatan=?7, \
             updated_at=datetime('now','localtime') WHERE id=?8"
                .to_string(),
            vec![
                req("nis", &Some(p.nis))?,
                clean(&p.nisn).unwrap_or_default(),
                req("nama_siswa", &Some(p.nama_siswa))?,
                p.jenis_kelamin,
                p.kelas_id.map(|v| v.to_string()).unwrap_or_default(),
                p.status.unwrap_or_default(),
                clean(&p.catatan).unwrap_or_default(),
                id.to_string(),
            ],
        )
        .await
        .map_err(dup_as_conflict("NIS / NISN sudah dipakai siswa lain."))?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Siswa".into() });
    }
    Ok(ok_message("Data siswa diperbarui."))
}

pub async fn delete_student(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<axum::response::Response> {
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    // CASCADE menghapus billings & parents -> berbahaya bila sudah ada uang masuk.
    let ada_bayar: i64 = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS n FROM transactions WHERE student_id=?1".to_string(),
            vec![id.to_string()],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);
    if ada_bayar > 0 {
        return Err(AppError::Conflict {
            detail: format!(
                "Siswa memiliki {ada_bayar} transaksi keuangan. Ubah status menjadi 'keluar/lulus' \
                 daripada menghapus (menjaga jejak audit)."
            ),
        });
    }
    let changed = state
        .db
        .execute_returning_count("DELETE FROM students WHERE id=?1".to_string(), vec![id.to_string()])
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Siswa".into() });
    }
    Ok(ok_message("Data siswa dan tagihannya dihapus."))
}

// ===========================================================================
// PARENTS (wali siswa)
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct ParentInput {
    pub student_id: i64,
    pub nama_ortu: String,
    pub hubungan: Option<String>,
    pub telepon: Option<String>,
    pub no_wa: String,
    pub pekerjaan: Option<String>,
    pub alamat: Option<String>,
}

pub async fn list_parents(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<ApiResponse<Value>> {
    let (limit, offset) = paging(&q);
    let rows = state
        .db
        .query_all_json(
            "SELECT p.*, s.nis, s.nama_siswa, k.nama_kelas \
             FROM parents p JOIN students s ON s.id=p.student_id \
             LEFT JOIN kelas k ON k.id=s.kelas_id \
             WHERE (p.nama_ortu LIKE '%'||?1||'%' OR s.nama_siswa LIKE '%'||?1||'%' OR p.no_wa LIKE '%'||?1||'%') \
             ORDER BY s.nama_siswa LIMIT ?2 OFFSET ?3"
                .to_string(),
            vec![q.q.unwrap_or_default(), limit.to_string(), offset.to_string()],
        )
        .await?;
    Ok(ApiResponse(json!({ "items": rows })))
}

pub async fn upsert_parent(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<ParentInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    let wa = normalize_wa(&p.no_wa)?;
    let hubungan = p.hubungan.unwrap_or_else(|| "ayah".into());
    if !["ayah", "ibu", "wali"].contains(&hubungan.as_str()) {
        return Err(AppError::Validation(
            "Hubungan harus: ayah, ibu, atau wali.".into(),
        ));
    }
    let ada = state
        .db
        .query_one_json("SELECT id FROM students WHERE id=?1".to_string(), vec![p.student_id.to_string()])
        .await?;
    if ada.is_none() {
        return Err(AppError::Validation(format!(
            "Siswa id {} tidak ditemukan.",
            p.student_id
        )));
    }

    // Satu siswa = satu wali tetap (UNIQUE di skema) -> pakai UPSERT.
    let id = state
        .db
        .insert(
            "INSERT INTO parents (student_id, nama_ortu, hubungan, telepon, no_wa, pekerjaan, alamat) \
             VALUES (?1,?2,?3,?4,?5,?6,?7) \
             ON CONFLICT(student_id) DO UPDATE SET \
               nama_ortu=excluded.nama_ortu, hubungan=excluded.hubungan, \
               telepon=excluded.telepon, no_wa=excluded.no_wa, \
               pekerjaan=excluded.pekerjaan, alamat=excluded.alamat"
                .to_string(),
            vec![
                p.student_id.to_string(),
                req("nama_ortu", &Some(p.nama_ortu))?,
                hubungan,
                clean(&p.telepon).unwrap_or_default(),
                wa.clone(),
                clean(&p.pekerjaan).unwrap_or_default(),
                clean(&p.alamat).unwrap_or_default(),
            ],
        )
        .await
        .map_err(dup_as_conflict("Data wali untuk siswa ini sudah ada."))?;

    Ok(ApiResponse(json!({ "id": id, "no_wa": wa })))
}

pub async fn delete_parent(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<axum::response::Response> {
    user.ensure_can_write()?;
    let changed = state
        .db
        .execute_returning_count("DELETE FROM parents WHERE id=?1".to_string(), vec![id.to_string()])
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Data wali".into() });
    }
    Ok(ok_message("Data wali dihapus."))
}

// ===========================================================================
// BILLING TYPES
// ===========================================================================

#[derive(Debug, Deserialize)]
pub struct BillingTypeInput {
    pub nama_tagihan: String,
    pub kode: String,
    pub kategori: Option<String>,
    pub nominal_default: Option<i64>,
    pub periode_type: Option<String>,
    pub is_aktif: Option<i64>,
}

pub async fn list_billing_types(
    State(state): State<AppState>,
    _user: AuthUser,
) -> AppResult<ApiResponse<Value>> {
    let rows = state
        .db
        .query_all_json(
            "SELECT * FROM billing_types ORDER BY kategori, nama_tagihan".to_string(),
            vec![],
        )
        .await?;
    Ok(ApiResponse(json!({ "items": rows })))
}

pub async fn create_billing_type(
    State(state): State<AppState>,
    user: AuthUser,
    Json(p): Json<BillingTypeInput>,
) -> AppResult<ApiResponse<Value>> {
    user.ensure_can_write()?;
    let kategori = p.kategori.unwrap_or_else(|| "spp".into());
    if !["spp", "jangka_pendek", "kegiatan", "sarana", "lainnya"].contains(&kategori.as_str()) {
        return Err(AppError::Validation("Kategori tagihan tidak valid.".into()));
    }
    let periode = p.periode_type.unwrap_or_else(|| "bulanan".into());
    if !["bulanan", "tahunan", "sekali"].contains(&periode.as_str()) {
        return Err(AppError::Validation("Periode harus bulanan/tahunan/sekali.".into()));
    }
    let nominal = p.nominal_default.unwrap_or(0);
    if nominal < 0 {
        return Err(AppError::Validation("Nominal tidak boleh negatif.".into()));
    }
    let kode = req("kode", &Some(p.kode.to_uppercase()))?;
    if kode.len() > 10 {
        return Err(AppError::Validation("Kode maksimal 10 karakter.".into()));
    }

    let id = state
        .db
        .insert(
            "INSERT INTO billing_types (nama_tagihan, kode, kategori, nominal_default, periode_type, is_aktif) \
             VALUES (?1,?2,?3,?4,?5,COALESCE(?6,1))"
                .to_string(),
            vec![
                req("nama_tagihan", &Some(p.nama_tagihan))?,
                kode,
                kategori,
                nominal.to_string(),
                periode,
                p.is_active.unwrap_or(1).to_string(),
            ],
        )
        .await
        .map_err(dup_as_conflict("Nama tagihan atau kode sudah digunakan."))?;
    Ok(ApiResponse(json!({ "id": id })))
}

pub async fn update_billing_type(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
    Json(p): Json<BillingTypeInput>,
) -> AppResult<axum::response::Response> {
    user.ensure_can_write()?;
    let changed = state
        .db
        .execute_returning_count(
            "UPDATE billing_types SET nama_tagihan=?1, kode=?2, kategori=COALESCE(?3,kategori), \
             nominal_default=?4, periode_type=COALESCE(?5,periode_type), is_aktif=COALESCE(?6,is_aktif) \
             WHERE id=?7"
                .to_string(),
            vec![
                req("nama_tagihan", &Some(p.nama_tagihan))?,
                p.kode.to_uppercase(),
                p.kategori.unwrap_or_default(),
                p.nominal_default.unwrap_or(0).max(0).to_string(),
                p.periode_type.unwrap_or_default(),
                p.is_active.map(|v| v.to_string()).unwrap_or_default(),
                id.to_string(),
            ],
        )
        .await
        .map_err(dup_as_conflict("Nama tagihan atau kode sudah digunakan."))?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Jenis tagihan".into() });
    }
    Ok(ok_message("Jenis tagihan diperbarui."))
}

pub async fn delete_billing_type(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<axum::response::Response> {
    if user.role() != "admin" {
        return Err(AppError::Forbidden);
    }
    let terpakai: i64 = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS n FROM billings WHERE billing_type_id=?1".to_string(),
            vec![id.to_string()],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);
    if terpakai > 0 {
        return Err(AppError::Conflict {
            detail: format!("{terpakai} tagihan memakai jenis ini. Nonaktifkan (is_aktif=0) saja."),
        });
    }
    let changed = state
        .db
        .execute_returning_count(
            "DELETE FROM billing_types WHERE id=?1".to_string(),
            vec![id.to_string()],
        )
        .await?;
    if changed == 0 {
        return Err(AppError::NotFound { entity: "Jenis tagihan".into() });
    }
    Ok(ok_message("Jenis tagihan dihapus."))
}

// ===========================================================================
// Helper pemetaan error UNIQUE -> 409 dengan pesan Indonesia yang jelas.
// ===========================================================================
fn dup_as_conflict(pesan: &'static str) -> impl Fn(AppError) -> AppError {
    move |e| match &e {
        AppError::Db(rusqlite::Error::SqliteFailure(err, Some(detail)))
            if err.code == rusqlite::ErrorCode::ConstraintViolation
                && detail.contains("UNIQUE") =>
        {
            AppError::Conflict { detail: pesan.into() }
        }
        _ => e,
    }
}

#[allow(dead_code)]
fn unused_guard(v: &Value) -> i64 {
    as_i64(v, "_").unwrap_or(0)
}
