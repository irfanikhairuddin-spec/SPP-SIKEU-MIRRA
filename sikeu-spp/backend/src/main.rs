//! ============================================================================
//! SIKEU-SPP | Backend Utama (Axum, port 8001)
//! MI Raden Rahmat Balongbendo - LP Ma'arif NU
//! "Mitra orang tua dalam mendidik putra-putri menjadi generasi Qur'ani"
//! ----------------------------------------------------------------------------
//! Alur start:
//!   1. Muat & validasi .env          (config.rs  -> fail-fast)
//!   2. Buka SQLite + WAL + schema    (db.rs      -> auto-create & seed)
//!   3. Bangun router /api            (routes.rs)
//!   4. Serve frontend statis         (tower-http ServeDir)
//!   5. Bind 127.0.0.1:8001 + buka browser
//! ============================================================================

mod auth;
mod bot_client;
mod config;
mod db;
mod error;
mod handlers;
mod middleware;
mod routes;

use crate::bot_client::BotClient;
use crate::config::Config;
use crate::db::Database;
use crate::middleware::AppState;
use axum::http::{header, HeaderValue, Method};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

/// Cari folder `database/` (berisi schema.sql & seed.sql) secara andal:
/// 1) relatif CWD, 2) samping executable, 3) naik hingga 3 level dari exe.
fn locate_sql_dir() -> PathBuf {
    let candidates = [
        PathBuf::from("../database"),
        PathBuf::from("database"),
        PathBuf::from("./../database"),
    ];
    for c in &candidates {
        if c.join("schema.sql").exists() {
            return c.clone();
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        for _ in 0..4 {
            let cand = dir.join("database");
            if cand.join("schema.sql").exists() {
                return cand;
            }
            if !dir.pop() {
                break;
            }
        }
    }
    // Fallback: biarkan db.rs menampilkan pesan error yang jelas.
    PathBuf::from("../database")
}

#[tokio::main]
async fn main() {
    // ---- Logging ke konsol + file (RUST_LOG dari .env, default info) ----
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=warn".into()),
        )
        .with_target(false)
        .init();

    if let Err(e) = run().await {
        tracing::error!("SIKEU-SPP backend berhenti: {}", e);
        eprintln!("\n[GAGAL] {e}\n");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    println!("============================================================");
    println!("  SIKEU-SPP  |  Sistem Informasi Keuangan SPP");
    println!("  MI Raden Rahmat Balongbendo - LP Ma'arif NU");
    println!("  \"Mitra orang tua dalam mendidik putra-putri menjadi");
    println!("   generasi Qur'ani\"");
    println!("============================================================");

    // 1. Konfigurasi (validasi fail-fast).
    let config = Arc::new(Config::from_env()?);
    config.ensure_directories()?;
    tracing::info!("Konfigurasi dimuat: bind {}:{}", config.host, config.port);

    // 2. Database: buka + WAL + terapkan schema + seed pertama kali.
    let db = Database::connect(&config)?;
    let sql_dir = locate_sql_dir();
    let report = db.initialize(&sql_dir).await?;
    println!(
        "  [DB] {} | users={} siswa={} {}",
        config.database_path.display(),
        report.total_users,
        report.total_siswa,
        if report.created_new { "(database baru dibuat)" } else { "" }
    );
    if report.applied_seed {
        println!("  [DB] Data awal (seed) berhasil dimasukkan.");
    }

    // 3. State + bot client.
    let bot = Arc::new(BotClient::new(config.clone()));
    let state = AppState { db, config: config.clone() };

    // 4. Router API + CORS lokal (frontend bisa dibuka via file:// juga).
    let api = routes::build_router(state.clone(), bot.clone());

    // 5. Frontend statis. ServeDir dengan fallback index.html untuk SPA ringan.
    let frontend = if config.frontend_dir.exists() {
        ServeDir::new(&config.frontend_dir)
            .fallback(axum::service::get_service(tower_http::services::ServeFile::new(
                config.frontend_dir.join("index.html"),
            )))
    } else {
        tracing::warn!("Folder frontend '{}' tidak ditemukan.", config.frontend_dir.display());
        ServeDir::new(".")
    };

    let cors = CorsLayer::new()
        .allow_origin(
            ["http://127.0.0.1:8001", "http://localhost:8001"]
                .iter()
                .map(|o| HeaderValue::from_str(o).unwrap())
                .collect::<Vec<_>>()
                .as_slice(),
        )
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]);

    let app = api
        .nest_service("/", frontend)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    // 6. Bind & serve.
    let addr: std::net::SocketAddr = config
        .bind_addr()
        .parse()
        .map_err(|e| format!("Alamat bind '{}' tidak valid: {}", config.bind_addr(), e))?;

    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            format!(
                "Port {} sudah dipakai aplikasi lain. Tutup program tsb atau ubah PORT di .env.",
                config.port
            )
            .into()
        } else {
            e.to_string()
        }
    })?;

    let url = format!("http://{}:{}", config.host, config.port);
    println!("  [OK] Server berjalan di {url}");
    println!("  Tekan Ctrl+C untuk menghentikan.\n");
    tracing::info!("Listening on {addr}");

    // Buka browser default (hanya Windows build installer; aman bila gagal).
    #[cfg(windows)]
    {
        let u = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            let _ = open::that(&u);
        });
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    println!("Server dihentikan dengan rapi. Terima kasih.");
    Ok(())
}

/// Ctrl+C (dan SIGTERM pada non-Windows) -> shutdown anggun.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// Lokasi database untuk backup manual (dipakai util later).
#[allow(dead_code)]
pub fn db_sidecar_paths(db_path: &Path) -> Vec<PathBuf> {
    // File WAL/SHM ikut dicopy saat backup agar data konsisten.
    let mut v = vec![db_path.to_path_buf()];
    for ext in ["-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{}", db_path.display(), ext));
        if p.exists() {
            v.push(p);
        }
    }
    v
}
