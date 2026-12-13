-- ============================================================================
-- SIKEU-SPP | Skema Database (SQLite 3)
-- MI Raden Rahmat Balongbendo - Naungan LP Ma'arif NU
-- Tagline: "Mitra orang tua dalam mendidik putra-putri menjadi generasi Qur'ani"
-- ----------------------------------------------------------------------------
-- ATURAN FILE INI:
--   * HANYA berisi CREATE TABLE dan CREATE INDEX.
--   * DILARANG menaruh perintah pengaturan koneksi (walau berupa apa pun) di
--     file ini. Pengaturan journal_mode=WAL, foreign_keys ON, synchronous=NORMAL
--     dan busy_timeout dijalankan dari kode Rust SAAT koneksi dibuka
--     (backend/src/db.rs pada FASE 2), karena perintah jenis itu bersifat
--     per-koneksi dan tidak tersimpan permanen di dalam file .sqlite.
--   * Idempotent: aman dijalankan berulang kali (IF NOT EXISTS).
-- ============================================================================

BEGIN TRANSACTION;

-- ----------------------------------------------------------------------------
-- 1. users        : Akun operator aplikasi (Bendahara / Admin / Kepala Madrasah)
--    Password disimpan sebagai hash bcrypt cost 10 (BUKAN plaintext).
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS users (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    username        TEXT    NOT NULL UNIQUE,
    password_hash   TEXT    NOT NULL,
    nama_lengkap    TEXT    NOT NULL,
    role            TEXT    NOT NULL DEFAULT 'bendahara'
                    CHECK (role IN ('admin', 'bendahara', 'kepsek')),
    no_wa           TEXT,
    is_active       INTEGER NOT NULL DEFAULT 1
                    CHECK (is_active IN (0, 1)),
    created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
    updated_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
    CHECK (length(username) BETWEEN 3 AND 50),
    CHECK (length(password_hash) >= 60)
);

-- ----------------------------------------------------------------------------
-- 2. kelas        : Rombongan belajar (kelas 1 s.d. 6 Madrasah Ibtidaiyah)
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS kelas (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    nama_kelas      TEXT    NOT NULL UNIQUE,
    tingkat         INTEGER NOT NULL
                    CHECK (tingkat BETWEEN 1 AND 6),
    wali_kelas      TEXT,
    nominal_spp     INTEGER NOT NULL DEFAULT 0
                    CHECK (nominal_spp >= 0),
    is_aktif        INTEGER NOT NULL DEFAULT 1
                    CHECK (is_aktif IN (0, 1)),
    created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime'))
);

-- ----------------------------------------------------------------------------
-- 3. students     : Data siswa aktif maupun alumni
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS students (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    nis             TEXT    NOT NULL UNIQUE,
    nisn            TEXT    UNIQUE,
    nama_siswa      TEXT    NOT NULL,
    jenis_kelamin   TEXT    NOT NULL
                    CHECK (jenis_kelamin IN ('L', 'P')),
    kelas_id        INTEGER NULL,
    tanggal_masuk   TEXT    NOT NULL DEFAULT (date('now', 'localtime')),
    status          TEXT    NOT NULL DEFAULT 'aktif'
                    CHECK (status IN ('aktif', 'pindah', 'lulus', 'keluar')),
    catatan         TEXT,
    created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
    updated_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
    FOREIGN KEY (kelas_id) REFERENCES kelas (id)
        ON UPDATE CASCADE
        ON DELETE SET NULL,
    CHECK (length(nis) BETWEEN 4 AND 20)
);

-- ----------------------------------------------------------------------------
-- 4. parents      : Data orang tua / wali siswa + nomor WhatsApp tujuan tagihan
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS parents (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id      INTEGER NOT NULL UNIQUE,
    nama_ortu       TEXT    NOT NULL,
    hubungan        TEXT    NOT NULL DEFAULT 'ayah'
                    CHECK (hubungan IN ('ayah', 'ibu', 'wali')),
    telepon         TEXT,
    no_wa           TEXT    NOT NULL,
    pekerjaan       TEXT,
    alamat          TEXT,
    is_aktif        INTEGER NOT NULL DEFAULT 1
                    CHECK (is_aktif IN (0, 1)),
    created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime')),
    FOREIGN KEY (student_id) REFERENCES students (id)
        ON UPDATE CASCADE
        ON DELETE CASCADE,
    -- Format WA Indonesia: 628xx s/d 628xxxxxxxxxxx (10-14 digit, tanpa '+' / spasi)
    CHECK (no_wa GLOB '62[0-9]*' AND length(no_wa) BETWEEN 10 AND 14)
);

-- ----------------------------------------------------------------------------
-- 5. billing_types: Master jenis tagihan (SPP, SDS, Seragam, Kegiatan, dll.)
--    periode_type menentukan bagaimana tagihan digenerate.
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS billing_types (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    nama_tagihan    TEXT    NOT NULL UNIQUE,
    kode            TEXT    NOT NULL UNIQUE,
    kategori        TEXT    NOT NULL DEFAULT 'spp'
                    CHECK (kategori IN ('spp', 'jangka_pendek', 'kegiatan', 'sarana', 'lainnya')),
    nominal_default INTEGER NOT NULL DEFAULT 0
                    CHECK (nominal_default >= 0),
    periode_type    TEXT    NOT NULL DEFAULT 'bulanan'
                    CHECK (periode_type IN ('bulanan', 'tahunan', 'sekali')),
    is_aktif        INTEGER NOT NULL DEFAULT 1
                    CHECK (is_aktif IN (0, 1)),
    created_at      TEXT    NOT NULL DEFAULT (datetime('now', 'localtime'))
);

-- ----------------------------------------------------------------------------
-- 6. billings     : Tagihan konkret per siswa per periode (detail pembayaran)
--    Satu baris = satu tagihan untuk satu siswa pada satu bulan/periode.
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS billings (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    student_id      INTEGER NOT NULL,
    billing_type_id INTEGER NOT NULL,
    kelas_id        INTEGER NULL,
    periode_bulan   INTEGER NOT NULL
                    CHECK (periode_bulan BETWEEN 1 AND 12),
    periode_tahun   INTEGER NOT NULL
                    CHECK (periode_tahun BETWEEN 2000 AND 2100),
    jumlah_tagihan  INTEGER NOT NULL
                    CHECK (jumlah_tagihan > 0),
    jumlah_dibayar  INTEGER NOT NULL DEFAULT 0
                    CHECK (jumlah_dibayar >= 0),
    status          TEXT    NOT NULL DEFAULT 'belum_bayar'
                    CHECK (status IN ('belum_bayar', 'sebagian', 'lunas', 'dibatalkan')),
    jatuh_tempo     TEXT    NOT NULL,
    keterangan      TEXT,
    created_at      INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    updated_at      INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    FOREIGN KEY (student_id) REFERENCES students (id)
        ON UPDATE CASCADE
        ON DELETE CASCADE,
    FOREIGN KEY (billing_type_id) REFERENCES billing_types (id)
        ON UPDATE CASCADE
        ON DELETE RESTRICT,
    FOREIGN KEY (kelas_id) REFERENCES kelas (id)
        ON UPDATE CASCADE
        ON DELETE SET NULL,
    -- Anti duplikat: satu siswa tidak boleh punya 2 tagihan sejenis di periode sama
    UNIQUE (student_id, billing_type_id, periode_bulan, periode_tahun),
    -- Lunas otomatis hanya jika dibayar <= tagihan (tidak ada overpay terselubung)
    CHECK (jumlah_dibayar <= jumlah_tagihan)
);

-- ----------------------------------------------------------------------------
-- 7. transactions : Jurnal transaksi keuangan (masuk dari pembayaran & keluar
--    dari pengeluaran). Bukti bayar disimpan sebagai file di uploads/bukti_bayar.
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS transactions (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    kode_transaksi      TEXT    NOT NULL UNIQUE,
    transaction_type    TEXT    NOT NULL
                        CHECK (transaction_type IN ('pemasukan', 'pengeluaran')),
    billing_id          INTEGER NULL,
    student_id          INTEGER NULL,
    user_id             INTEGER NOT NULL,
    jumlah              INTEGER NOT NULL
                        CHECK (jumlah > 0),
    metode_bayar        TEXT    NULL
                        CHECK (metode_bayar IS NULL OR metode_bayar IN ('tunai', 'transfer', 'qris')),
    tanggal_transaksi   TEXT    NOT NULL DEFAULT (date('now', 'localtime')),
    bukti_bayar_path    TEXT,
    status_verifikasi   TEXT    NOT NULL DEFAULT 'terverifikasi'
                        CHECK (status_verifikasi IN ('pending', 'terverifikasi', 'ditolak')),
    catatan             TEXT,
    sumber              TEXT    NOT NULL DEFAULT 'manual'
                        CHECK (sumber IN ('manual', 'bot_wa', 'import')),
    created_at          INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    FOREIGN KEY (billing_id) REFERENCES billings (id)
        ON UPDATE CASCADE
        ON DELETE SET NULL,
    FOREIGN KEY (student_id) REFERENCES students (id)
        ON UPDATE CASCADE
        ON DELETE SET NULL,
    FOREIGN KEY (user_id) REFERENCES users (id)
        ON UPDATE CASCADE
        ON DELETE RESTRICT
);

-- ----------------------------------------------------------------------------
-- 8. expenses       : Pengeluaran operasional madrasah yang tidak terkait siswa
-- ----------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS expenses (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    kode_pengeluaran TEXT   NOT NULL UNIQUE,
    user_id         INTEGER NOT NULL,
    kategori        TEXT    NOT NULL
                    CHECK (kategori IN ('operasional', 'gaji_honor', 'sarana_prasarana', 'kegiatan', 'listrik_air', 'lainnya')),
    uraian          TEXT    NOT NULL,
    jumlah          INTEGER NOT NULL
                    CHECK (jumlah > 0),
    tanggal         TEXT    NOT NULL DEFAULT (date('now', 'localtime')),
    bukti_path      TEXT,
    metode_bayar    TEXT    NULL
                    CHECK (metode_bayar IS NULL OR metode_bayar IN ('tunai', 'transfer', 'qris')),
    catatan         TEXT,
    created_at      INTEGER NOT NULL DEFAULT (strftime('%s','now')),
    FOREIGN KEY (user_id) REFERENCES users (id)
        ON UPDATE CASCADE
        ON DELETE RESTRICT
);

-- ============================================================================
-- INDEX : Dipercepat untuk query laporan bulanan, rekap per kelas & dashboard
-- ============================================================================

-- users
CREATE INDEX IF NOT EXISTS idx_users_role          ON users (role, is_active);

-- kelas
CREATE INDEX IF NOT EXISTS idx_kelas_aktif         ON kelas (is_aktif, tingkat);

-- students
CREATE INDEX IF NOT EXISTS idx_students_kelas      ON students (kelas_id);
CREATE INDEX IF NOT EXISTS idx_students_status     ON students (status);
CREATE INDEX IF NOT EXISTS idx_students_nama       ON students (nama_siswa);

-- parents
CREATE INDEX IF NOT EXISTS idx_parents_no_wa       ON parents (no_wa);
CREATE INDEX IF NOT EXISTS idx_parents_student     ON parents (student_id);

-- billing_types
CREATE INDEX IF NOT EXISTS idx_bt_kategori         ON billing_types (kategori, is_aktif);

-- billings (paling sering dibaca -> index komposit laporan)
CREATE INDEX IF NOT EXISTS idx_billings_periode    ON billings (periode_tahun, periode_bulan, status);
CREATE INDEX IF NOT EXISTS idx_billings_student    ON billings (student_id, periode_tahun DESC);
CREATE INDEX IF NOT EXISTS idx_billings_type       ON billings (billing_type_id);
CREATE INDEX IF NOT EXISTS idx_billings_kelas      ON billings (kelas_id, status);
CREATE INDEX IF NOT EXISTS idx_billings_jatuh_tempo ON billings (jatuh_tempo, status);

-- transactions
CREATE INDEX IF NOT EXISTS idx_trx_tanggal         ON transactions (tanggal_transaksi);
CREATE INDEX IF NOT EXISTS idx_trx_type_status     ON transactions (transaction_type, status_verifikasi);
CREATE INDEX IF NOT EXISTS idx_trx_billing         ON transactions (billing_id);
CREATE INDEX IF NOT EXISTS idx_trx_student         ON transactions (student_id, tanggal_transaksi DESC);
CREATE INDEX IF NOT EXISTS idx_trx_user            ON transactions (user_id);

-- expenses
CREATE INDEX IF NOT EXISTS idx_expenses_tanggal    ON expenses (tanggal);
CREATE INDEX IF NOT EXISTS idx_expenses_kategori   ON expenses (kategori, tanggal);
CREATE INDEX IF NOT EXISTS idx_expenses_user       ON expenses (user_id);

COMMIT;
