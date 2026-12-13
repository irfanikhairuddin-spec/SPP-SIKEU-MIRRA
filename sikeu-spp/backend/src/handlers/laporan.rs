//! ============================================================================
//! SIKEU-SPP | Handler Laporan & Dashboard
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Semua angka dihitung langsung dari SQL (INTEGER rupiah) agar konsisten.
//! Akses: semua role login (kepsek read-only memang target utamanya).
//! ============================================================================

use crate::error::{AppResult, ApiResponse};
use crate::middleware::{AppState, AuthUser};
use axum::extract::{Query, State};
use chrono::{Datelike, Local};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
pub struct PeriodFilter {
    pub tahun: Option<i32>,
}

/// GET /api/dashboard — kartu angka untuk beranda.
pub async fn dashboard(State(state): State<AppState>, _user: AuthUser) -> AppResult<ApiResponse<Value>> {
    let now = Local::now();
    let (y, m) = (now.year(), now.month() as u32);

    let siswa_aktif: i64 = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS n FROM students WHERE status='aktif'".to_string(),
            vec![],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);

    let bulan_ini = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS jumlah_tagihan, \
                    COALESCE(SUM(jumlah_tagihan),0) AS total_tagihan, \
                    COALESCE(SUM(jumlah_dibayar),0) AS total_dibayar, \
                    SUM(CASE WHEN status='lunas' THEN 1 ELSE 0 END) AS lunas, \
                    SUM(CASE WHEN status='belum_bayar' THEN 1 ELSE 0 END) AS belum, \
                    SUM(CASE WHEN status='sebagian' THEN 1 ELSE 0 END) AS sebagian \
             FROM billings WHERE periode_tahun=?1 AND periode_bulan=?2"
                .to_string(),
            vec![y.to_string(), m.to_string()],
        )
        .await?
        .unwrap_or(json!({}));

    let pemasukan_bulan: i64 = state
        .db
        .query_one_json(
            "SELECT COALESCE(SUM(jumlah),0) AS n FROM transactions \
             WHERE transaction_type='pemasukan' AND status_verifikasi='terverifikasi' \
               AND tanggal_transaksi LIKE ?1",
            vec![format!("{y:04}-{m:02}-%")],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);

    let pengeluaran_bulan: i64 = state
        .db
        .query_one_json(
            "SELECT COALESCE(SUM(jumlah),0) AS n FROM expenses WHERE tanggal LIKE ?1",
            vec![format!("{y:04}-{m:02}-%")],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);

    // Tunggakan menunggak jatuh tempo (untuk banner pengingat WA massal FASE 4).
    let overdue: i64 = state
        .db
        .query_one_json(
            "SELECT COUNT(*) AS n FROM billings \
             WHERE status IN ('belum_bayar','sebagian') AND jatuh_tempo < date('now','localtime')",
            vec![],
        )
        .await?
        .and_then(|r| r["n"].as_i64())
        .unwrap_or(0);

    let saldo = pemasukan_bulan - pengeluaran_bulan;

    Ok(ApiResponse(json!({
        "periode": { "tahun": y, "bulan": m },
        "siswa_aktif": siswa_aktif,
        "tagihan_bulan_ini": bulan_ini,
        "pemasukan_bulan": pemasukan_bulan,
        "pengeluaran_bulan": pengeluaran_bulan,
        "saldo_bulan": saldo,
        "tagihan_lewat_jatuh_tempo": overdue,
        "madrasah": {
            "nama": "MI Raden Rahmat Balongbendo",
            "naungan": "LP Ma'arif NU",
            "tagline": "Mitra orang tua dalam mendidik putra-putri menjadi generasi Qur'ani"
        }
    })))
}

/// GET /api/laporan/tahunan?tahun=YYYY — rekap 12 bulan + per kelas.
pub async fn laporan_tahunan(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(f): Query<PeriodFilter>,
) -> AppResult<ApiResponse<Value>> {
    let tahun = f.tahun.unwrap_or_else(|| Local::now().year());

    let per_bulan = state
        .db
        .query_all_json(
            "SELECT periode_bulan AS bulan, \
                    COUNT(*) AS jumlah_tagihan, \
                    SUM(jumlah_tagihan) AS total_tagihan, \
                    SUM(jumlah_dibayar) AS total_dibayar, \
                    SUM(jumlah_tagihan - jumlah_dibayar) AS tunggakan, \
                    SUM(CASE WHEN status='lunas' THEN 1 ELSE 0 END) AS lunas \
             FROM billings WHERE periode_tahun=?1 \
             GROUP BY periode_bulan ORDER BY periode_bulan"
                .to_string(),
            vec![tahun.to_string()],
        )
        .await?;

    let per_kelas = state
        .db
        .query_all_json(
            "SELECT k.nama_kelas, \
                    COUNT(b.id) AS jumlah_tagihan, \
                    COALESCE(SUM(b.jumlah_tagihan),0) AS total_tagihan, \
                    COALESCE(SUM(b.jumlah_dibayar),0) AS total_dibayar, \
                    COALESCE(SUM(b.jumlah_tagihan - b.jumlah_dibayar),0) AS tunggakan \
             FROM kelas k LEFT JOIN billings b ON b.kelas_id=k.id AND b.periode_tahun=?1 \
             GROUP BY k.id ORDER BY k.tingkat"
                .to_string(),
            vec![tahun.to_string()],
        )
        .await?;

    Ok(ApiResponse(json!({ "tahun": tahun, "per_bulan": per_bulan, "per_kelas": per_kelas })))
}

/// GET /api/laporan/tunggakan — daftar tunggakan per siswa (bahan broadcast WA).
pub async fn laporan_tunggakan(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(f): Query<PeriodFilter>,
) -> AppResult<ApiResponse<Value>> {
    let tahun = f.tahun.unwrap_or_else(|| Local::now().year());
    let rows = state
        .db
        .query_all_json(
            "SELECT s.id AS student_id, s.nis, s.nama_siswa, k.nama_kelas, \
                    p.nama_ortu, p.no_wa, \
                    COUNT(b.id) AS jumlah_belum, \
                    SUM(b.jumlah_tagihan - b.jumlah_dibayar) AS total_tunggakan, \
                    MIN(b.jatuh_tempo) AS tertua \
             FROM billings b \
             JOIN students s ON s.id=b.student_id \
             LEFT JOIN kelas k ON k.id=b.kelas_id \
             LEFT JOIN parents p ON p.student_id=s.id \
             WHERE b.status IN ('belum_bayar','sebagian') AND b.periode_tahun<=?1 \
             GROUP BY s.id \
             ORDER BY total_tunggakan DESC"
                .to_string(),
            vec![tahun.to_string()],
        )
        .await?;
    Ok(ApiResponse(json!({ "items": rows, "total_siswa": rows.len() })))
}

/// GET /api/laporan/jurnal?tahun=&bulan= — buku kas harian (sudah difilter di
/// handler transaksi; ini versi ringkas khusus cetak).
pub async fn jurnal_kas(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(f): Query<super::keuangan::TrxFilter>,
) -> AppResult<ApiResponse<Value>> {
    let prefix = format!(
        "{:04}-{:02}",
        f.tahun.unwrap_or_else(|| Local::now().year()),
        f.bulan.unwrap_or_else(|| Local::now().month())
    );
    let rows = state
        .db
        .query_all_json(
            "SELECT tanggal_transaksi AS tanggal, transaction_type AS tipe, \
                    jumlah, metode_bayar, catatan, sumber \
             FROM transactions WHERE tanggal_transaksi LIKE ?1||'%' \
               AND status_verifikasi='terverifikasi' \
             UNION ALL \
             SELECT tanggal, 'pengeluaran', jumlah, COALESCE(metode_bayar,'tunai'), uraian, 'manual' \
             FROM expenses WHERE tanggal LIKE ?1||'%' \
             ORDER BY tanggal"
                .to_string(),
            vec![prefix.clone()],
        )
        .await?;

    let masuk: i64 = rows
        .iter()
        .filter(|r| r["tipe"].as_str() == Some("pemasukan"))
        .filter_map(|r| r["jumlah"].as_i64())
        .sum();
    let keluar: i64 = rows
        .iter()
        .filter(|r| r["tipe"].as_str() == Some("pengeluaran"))
        .filter_map(|r| r["jumlah"].as_i64())
        .sum();

    Ok(ApiResponse(json!({
        "periode": prefix,
        "items": rows,
        "total_masuk": masuk,
        "total_keluar": keluar,
        "saldo": masuk - keluar,
    })))
}
