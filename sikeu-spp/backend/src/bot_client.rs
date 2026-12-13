//! ============================================================================
//! SIKEU-SPP | Modul Bot-Client (komunikasi Backend -> Flask Bot WA port 3001)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! ----------------------------------------------------------------------------
//! Versi core FASE 2: fungsi kirim pesan via reqwest dengan timeout ketat.
//! Dipakai endpoint broadcast (FASE 4). Kegagalan bot TIDAK membuat request
//! gagal total — dikembalikan sebagai daftar hasil per nomor.
//! ============================================================================

use crate::config::Config;
use crate::error::{AppError, AppResult};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Serialize)]
pub struct SendRequest {
    pub api_key: String,
    pub tujuan: String,   // no_wa format 628...
    pub pesan: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendResult {
    pub tujuan: String,
    pub sukses: bool,
    pub pesan: String,
}

/// Client tipis di atas satu reqwest::Client (connection pool internal reuse).
pub struct BotClient {
    http: reqwest::Client,
    config: std::sync::Arc<Config>,
}

impl BotClient {
    pub fn new(config: std::sync::Arc<Config>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30)) // Selenium butuh waktu buka chat
            .connect_timeout(Duration::from_secs(3))
            .pool_max_idle_per_host(2) // hemat RAM
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http, config }
    }

    /// Cek apakah bot hidup (GET /health di Flask). Cepat, untuk badge status UI.
    pub async fn is_alive(&self) -> bool {
        let url = match self.config.bot_api_url.strip_suffix("/send-message") {
            Some(base) => format!("{base}/health"),
            None => return false,
        };
        matches!(
            self.http.get(&url).send().await.map(|r| r.status().is_success()),
            Ok(true)
        )
    }

    /// Kirim satu pesan teks. Error jaringan/5xx -> Err(AppError::Bot).
    pub async fn send_one(&self, tujuan: &str, pesan: &str) -> AppResult<Value> {
        if pesan.trim().is_empty() {
            return Err(AppError::Validation("Pesan tidak boleh kosong.".into()));
        }
        let body = SendRequest {
            api_key: self.config.bot_api_key.clone(),
            tujuan: tujuan.to_string(),
            pesan: pesan.to_string(),
        };

        let resp = self
            .http
            .post(&self.config.bot_api_url)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                AppError::Bot(format!(
                    "Bot WhatsApp tidak terjangkau di {} ({})",
                    self.config.bot_api_url, e
                ))
            })?;

        let status = resp.status();
        let json: Value = resp
            .json()
            .await
            .map_err(|e| AppError::Bot(format!("Respons bot bukan JSON: {}", e)))?;

        if !status.is_success() {
            let msg = json
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("Bot menolak permintaan");
            return Err(AppError::Bot(msg.to_string()));
        }
        Ok(json)
    }
}
