-- ============================================================================
-- SIKEU-SPP | Seed Data (Data Awal Wajib)
-- MI Raden Rahmat Balongbendo - Naungan LP Ma'arif NU
-- Tagline: "Mitra orang tua dalam mendidik putra-putri menjadi generasi Qur'ani"
-- ----------------------------------------------------------------------------
-- CARA PAKAI : Jalankan SETELAH schema.sql. Idempotent (INSERT OR IGNORE),
--              aman dijalankan berulang kali tanpa Duplikat error.
-- AKUN AWAL  : username = bendahara | password = password123
--              (hash bcrypt cost 10 di bawah sudah diverifikasi cocok)
-- PERINGATAN : GANTI password 'password123' segera setelah login pertama!
-- ============================================================================

BEGIN TRANSACTION;

-- ----------------------------------------------------------------------------
-- 1. users -> 1 akun Bendahara (password asli: password123)
--    Hash: $2b$10$T3aL/VIeBnAmerwRZDJUjuTKknUQlogwmyqe/Z8P13f24k1Ou2h4q
-- ----------------------------------------------------------------------------
INSERT OR IGNORE INTO users (username, password_hash, nama_lengkap, role, no_wa, is_active)
VALUES (
    'bendahara',
    '$2b$10$T3aL/VIeBnAmerwRZDJUjuTKknUQlogwmyqe/Z8P13f24k1Ou2h4q',
    'Bendahara MI Raden Rahmat Balongbendo',
    'bendahara',
    '6281234567890',
    1
);

-- ----------------------------------------------------------------------------
-- 2. kelas -> 1 kelas contoh (Kelas 1A), SPP Rp 75.000 / bulan
-- ----------------------------------------------------------------------------
INSERT OR IGNORE INTO kelas (nama_kelas, tingkat, wali_kelas, nominal_spp, is_aktif)
VALUES ('1A', 1, 'Ustadzah Siti Aminah, S.Pd.', 75000, 1);

-- ----------------------------------------------------------------------------
-- 3. students -> 1 siswa contoh
-- ----------------------------------------------------------------------------
INSERT OR IGNORE INTO students (nis, nisn, nama_siswa, jenis_kelamin, kelas_id, tanggal_masuk, status)
VALUES (
    '20260001',
    '0123456789',
    'Ahmad Zakiyan Fauzi',
    'L',
    (SELECT id FROM kelas WHERE nama_kelas = '1A'),
    date('now', 'localtime'),
    'aktif'
);

-- ----------------------------------------------------------------------------
-- 4. parents -> 1 orang tua/wali siswa contoh (WA format 62...)
-- ----------------------------------------------------------------------------
INSERT OR IGNORE INTO parents (student_id, nama_ortu, hubungan, telepon, no_wa, pekerjaan, alamat, is_aktif)
VALUES (
    (SELECT id FROM students WHERE nis = '20260001'),
    'Bapak Hendra Fauzi',
    'ayah',
    '031-8990001',
    '6281234567890',
    'Wiraswasta',
    'Dsn. Kedung Bendo RT 02/RW 01, Balongbendo, Sidoarjo',
    1
);

-- ----------------------------------------------------------------------------
-- 5. billing_types -> 1 jenis tagihan utama (SPP Bulanan)
-- ----------------------------------------------------------------------------
INSERT OR IGNORE INTO billing_types (nama_tagihan, kode, kategori, nominal_default, periode_type, is_aktif)
VALUES ('SPP Bulanan', 'SPP', 'spp', 75000, 'bulanan', 1);

-- ----------------------------------------------------------------------------
-- 6. billings -> 1 tagihan contoh untuk siswa tsb pada periode berjalan
-- ----------------------------------------------------------------------------
INSERT OR IGNORE INTO billings
    (student_id, billing_type_id, kelas_id, periode_bulan, periode_tahun,
     jumlah_tagihan, jumlah_dibayar, status, jatuh_tempo, keterangan)
VALUES (
    (SELECT id FROM students WHERE nis = '20260001'),
    (SELECT id FROM billing_types WHERE kode = 'SPP'),
    (SELECT id FROM kelas WHERE nama_kelas = '1A'),
    CAST(strftime('%m', 'now', 'localtime') AS INTEGER),
    CAST(strftime('%Y', 'now', 'localtime') AS INTEGER),
    75000,
    0,
    'belum_bayar',
    date('now', 'localtime', '+1 month', 'start of month', '+14 days'),
    'Tagihan SPP periode berjalan - MI Raden Rahmat Balongbendo'
);

COMMIT;
