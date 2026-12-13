//! ============================================================================
//! SIKEU-SPP | Konfigurasi Aplikasi (dibaca dari file .env)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Validasi dilakukan di sini (fail-fast saat start), BUKAN di handler:
//! aplikasi menolak jalan jika JWT_SECRET pendek / PORT salah, sehingga
//! bug konfigurasi tidak berubah menjadi 500 acak di runtime.
//! ============================================================================

use crate::error::AppError;
use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_path: PathBuf,
    pub jwt_secret: String,
    pub jwt_expire_hours: i64,
    pub upload_dir: PathBuf,
    pub max_upload_size: u64,
    pub bot_api_url: String,
    pub bot_api_key: String,
    /// Folder frontend statis (relatif terhadap folder kerja backend).
    pub frontend_dir: PathBuf,
}

/// Ambil variabel wajib dari environment, dengan pesan error yang jelas.
fn required(key: &str) -> Result<String, AppError> {
    env::var(key)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map_err(|_| AppError::Config(format!("Variabel wajib '{key}' tidak ada di file .env")))
}

/// Ambil variabel opsional dengan nilai default.
fn optional(key: &str, default: &str) -> String {
    match env::var(key) {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => default.to_string(),
    }
}

impl Config {
    /// Muat .env (dari folder backend/), lalu validasi seluruh nilainya.
    pub fn from_env() -> Result<Self, AppError> {
        // dotenvy mencari .env mulai folder kerja saat ini; jika installer
        // menjalankan exe dari folder lain, coba juga folder samping exe.
        if dotenvy::dotenv().is_err() {
            if let Ok(exe) = env::current_exe() {
                if let Some(dir) = exe.parent() {
                    let alt = dir.join(".env");
                    if alt.exists() {
                        let _ = dotenvy::from_path(&alt);
                    }
                }
            }
        }

        let host = required("HOST")?;
        if host != "127.0.0.1" && host != "localhost" && !host.starts_with("0.0.0.0") {
            return Err(AppError::Config(format!(
                "HOST '{host}' tidak dikenal. Gunakan 127.0.0.1 (disarankan) atau 0.0.0.0"
            )));
        }

        let port: u16 = required("PORT")?
            .parse()
            .map_err(|_| AppError::Config("PORT harus angka 1-65535".into()))?;

        let jwt_secret = required("JWT_SECRET")?;
        if jwt_secret.len() < 32 {
            return Err(AppError::Config(
                "JWT_SECRET terlalu pendek (minimal 32 karakter). Buat acak dengan: openssl rand -hex 32"
                    .into(),
            ));
        }
        if jwt_secret.starts_with("ganti_dengan") {
            return Err(AppError::Config(
                "JWT_SECRET masih nilai contoh. Ganti di file .env sebelum digunakan!".into(),
            ));
        }

        let jwt_expire_hours: i64 = optional("JWT_EXPIRE_HOURS", "12")
            .parse()
            .map_err(|_| AppError::Config("JWT_EXPIRE_HOURS harus angka".into()))?;
        if !(1..=168).contains(&jwt_expire_hours) {
            return Err(AppError::Config(
                "JWT_EXPIRE_HOURS harus antara 1 dan 168 (7 hari)".into(),
            ));
        }

        let database_path = PathBuf::from(required("DATABASE_PATH")?);
        let upload_dir = PathBuf::from(required("UPLOAD_DIR")?);
        let frontend_dir = PathBuf::from(optional("FRONTEND_DIR", "../frontend"));

        let max_upload_size: u64 = optional("MAX_UPLOAD_SIZE", "2097152")
            .parse()
            .map_err(|_| AppError::Config("MAX_UPLOAD_SIZE harus angka byte".into()))?;
        if max_upload_size == 0 || max_upload_size > 10_485_760 {
            return Err(AppError::Config(
                "MAX_UPLOAD_SIZE harus antara 1 byte dan 10 MB (10485760)".into(),
            ));
        }

        let bot_api_url = required("BOT_API_URL")?;
        if !bot_api_url.starts_with("http://") && !bot_api_url.starts_with("https://") {
            return Err(AppError::Config(
                "BOT_API_URL harus dimulai dengan http:// atau https://".into(),
            ));
        }
        let bot_api_key = optional("BOT_API_KEY", "");

        Ok(Self {
            host,
            port,
            database_path,
            jwt_secret,
            jwt_expire_hours,
            upload_dir,
            max_upload_size,
            bot_api_url,
            bot_api_key,
            frontend_dir,
        })
    }

    /// Alamat bind penuh untuk Axum, mis. "127.0.0.1:8001".
    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Pastikan folder pendukung benar-benar ada sebelum server start.
    /// Mengembalikan error jelas bila tidak bisa dibuat (disk penuh / izin).
    pub fn ensure_directories(&self) -> Result<(), AppError> {
        // Folder induk database (mis. ../database) harus ada.
        if let Some(parent) = self.database_path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    AppError::Config(format!(
                        "Gagal membuat folder database '{}': {}",
                        parent.display(),
                        e
                    ))
                })?;
            }
        }
        std::fs::create_dir_all(&self.upload_dir).map_err(|e| {
            AppError::Config(format!(
                "Gagal membuat folder upload '{}': {}",
                self.upload_dir.display(),
                e
            ))
        })?;
        Ok(())
    }
}
