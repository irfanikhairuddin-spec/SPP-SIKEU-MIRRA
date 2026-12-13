//! ============================================================================
//! SIKEU-SPP | Lapisan Database (rusqlite + SQLite WAL)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Desain untuk PC RAM 4GB:
//!   * Satu `Connection` tunggal dibungkus Arc<tokio::sync::Mutex> (BUKAN pool).
//!     SQLite+WAL cukup 1 writer -> hemat RAM & thread.
//!   * Semua query jalan di `spawn_blocking` agar runtime async tak pernah
//!     terblokir I/O disk.
//!   * Pengaturan koneksi (journal_mode, foreign_keys, busy_timeout) dijalankan
//!     DI SINI saat koneksi dibuka — bukan di schema.sql — karena bersifat
//!     per-koneksi dan tidak tersimpan permanen di file .sqlite.
//! ============================================================================

use crate::config::Config;
use crate::error::{AppError, AppResult};
use rusqlite::{Connection, ToSql};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex;

/// Handle state yang dibagikan ke seluruh handler Axum.
pub type Db = Arc<Database>;

pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

/// Ringkasan hasil inisialisasi database saat start.
#[derive(Debug)]
pub struct DbInitReport {
    pub created_new: bool,
    pub applied_seed: bool,
    pub total_users: i64,
    pub total_siswa: i64,
}

impl Database {
    /// Buka (atau buat) file SQLite dan terapkan pengaturan koneksi.
    pub fn connect(config: &Config) -> AppResult<Db> {
        let path: &Path = config.database_path.as_path();

        let conn = Connection::open(path).map_err(|e| {
            AppError::Config(format!(
                "Tidak bisa membuka database '{}': {}. Pastikan folder dapat ditulis.",
                path.display(),
                e
            ))
        })?;

        // ---- Pengaturan koneksi (per-connection, wajib setiap kali buka) ----
        // WAL                 : pembaca tidak terblokir oleh penulis.
        // synchronous=NORMAL  : aman dengan WAL, jauh lebih cepat dari FULL.
        // busy_timeout=5000   : hindari "database is locked" saat bot WA menulis
        //                       bersamaan dengan bendahara.
        // cache_size=-8000    : batasi cache ~8MB (target RAM proses <20MB).
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             PRAGMA busy_timeout=5000;
             PRAGMA temp_store=MEMORY;
             PRAGMA cache_size=-8000;",
        )
        .map_err(|e| AppError::Config(format!("Gagal menerapkan PRAGMA SQLite: {}", e)))?;

        Ok(Arc::new(Self {
            conn: Arc::new(Mutex::new(conn)),
        }))
    }

    /// Jalankan closure dengan akses EKSKLUSIF ke koneksi di blocking pool.
    /// Ini satu-satunya pintu handler ke DB -> mustahil lupa spawn_blocking.
    pub async fn with_conn<F, T>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            // blocking_lock: legal di dalam spawn_blocking, tanpa memblokir async.
            let mut guard = conn.blocking_lock();
            f(&mut guard)
        })
        .await
        .map_err(|e| AppError::Internal(format!("Task database dihentikan: {}", e)))?
    }

    /// Inisialisasi saat aplikasi start:
    /// 1) terapkan schema.sql (idempotent), 2) seed bila users kosong,
    /// 3) quick_check integritas.
    pub async fn initialize(&self, sql_dir: &Path) -> AppResult<DbInitReport> {
        let schema_sql = std::fs::read_to_string(sql_dir.join("schema.sql")).map_err(|e| {
            AppError::Config(format!(
                "File schema.sql tidak terbaca di '{}': {}",
                sql_dir.display(),
                e
            ))
        })?;
        // seed.sql opsional: bila tidak ada, aplikasi tetap jalan.
        let seed_sql = std::fs::read_to_string(sql_dir.join("seed.sql")).unwrap_or_default();

        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || -> AppResult<DbInitReport> {
            let mut guard = conn.blocking_lock();

            let had_tables: bool = guard
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='users'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0)
                > 0;

            guard
                .execute_batch(&schema_sql)
                .map_err(|e| AppError::Config(format!("Gagal menerapkan schema.sql: {}", e)))?;

            let user_count: i64 = guard
                .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
                .map_err(|e| AppError::Config(format!("Gagal membaca tabel users: {}", e)))?;

            let mut applied_seed = false;
            if user_count == 0 && !seed_sql.is_empty() {
                guard
                    .execute_batch(&seed_sql)
                    .map_err(|e| AppError::Config(format!("Gagal menerapkan seed.sql: {}", e)))?;
                applied_seed = true;
            }

            // quick_check (bukan integrity_check penuh) -> start cepat di HDD lama.
            let check: String = guard
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .unwrap_or_else(|_| "tidak diketahui".into());
            if check != "ok" {
                tracing::warn!("Periksa integritas database (quick_check): {}", check);
            }

            Ok(DbInitReport {
                created_new: !had_tables,
                applied_seed,
                total_users: guard
                    .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
                    .unwrap_or(0),
                total_siswa: guard
                    .query_row("SELECT COUNT(*) FROM students", [], |r| r.get(0))
                    .unwrap_or(0),
            })
        })
        .await
        .map_err(|e| AppError::Internal(format!("Task init DB dihentikan: {}", e)))?
    }

    /// Helper INSERT dengan parameter dinamis -> mengembalikan rowid baru.
    pub async fn insert(&self, sql: String, args: Vec<String>) -> AppResult<i64> {
        self.with_conn(move |conn| {
            let refs: Vec<&dyn ToSql> = args.iter().map(|s| s as &dyn ToSql).collect();
            conn.execute(sql.as_str(), refs.as_slice())?;
            Ok(conn.last_insert_rowid())
        })
        .await
    }

    /// Query banyak baris menjadi array JSON (nama kolom -> key). Praktis untuk
    /// endpoint daftar tanpa membuat struct baru tiap fitur.
    pub async fn query_all_json(
        &self,
        sql: String,
        args: Vec<String>,
    ) -> AppResult<Vec<serde_json::Value>> {
        self.with_conn(move |conn| {
            let refs: Vec<&dyn ToSql> = args.iter().map(|s| s as &dyn ToSql).collect();
            let mut stmt = conn.prepare_cached(sql.as_str())?;
            let cols: Vec<String> = (0..stmt.column_count())
                .map(|i| stmt.column_name(i).unwrap_or("?").to_string())
                .collect();
            let mut rows = stmt.query(refs.as_slice())?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let mut map = serde_json::Map::new();
                for (i, name) in cols.iter().enumerate() {
                    let v: rusqlite::types::Value = row.get(i)?;
                    map.insert(name.clone(), json_from_sqlite(v));
                }
                out.push(serde_json::Value::Object(map));
            }
            Ok(out)
        })
        .await
    }

    /// Query satu baris menjadi JSON, atau None.
    pub async fn query_one_json(
        &self,
        sql: String,
        args: Vec<String>,
    ) -> AppResult<Option<serde_json::Value>> {
        let mut rows = self.query_all_json(sql, args).await?;
        Ok(rows.pop())
    }

    /// Eksekusi UPDATE/DELETE -> jumlah baris terpengaruh.
    pub async fn execute_returning_count(&self, sql: String, args: Vec<String>) -> AppResult<usize> {
        self.with_conn(move |conn| {
            let refs: Vec<&dyn ToSql> = args.iter().map(|s| s as &dyn ToSql).collect();
            Ok(conn.execute(sql.as_str(), refs.as_slice())?)
        })
        .await
    }
}

/// Konversi nilai SQLite -> JSON. Uang disimpan INTEGER rupiah (presisi eksak).
fn json_from_sqlite(v: rusqlite::types::Value) -> serde_json::Value {
    use rusqlite::types::Value as SV;
    match v {
        SV::Null => serde_json::Value::Null,
        SV::Integer(i) => serde_json::json!(i),
        SV::Real(f) => serde_json::json!(f),
        SV::Text(s) => serde_json::json!(s),
        SV::Blob(b) => serde_json::json!(format!("<blob {} bytes>", b.len())),
    }
}
