use std::env;

fn main() {
    let dir = sqlcipher_src::source_dir();
    let ltc_inc = dir.join(sqlcipher_src::LIBTOMCRYPT_INCLUDE_DIR);
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    // 1. Compile pure-C libtomcrypt (AES, SHA-256, SHA-512, HMAC, PBKDF2, Fortuna PRNG)
    //    No OpenSSL, no Perl, identical across Windows, macOS, Linux, Android NDK, and iOS.
    let mut ltc = cc::Build::new();
    ltc.include(&ltc_inc)
        .define("LTC_SOURCE", None)
        .define("LTC_NO_TEST", None)
        .define("LTC_NO_ASM", None)
        .define("LTC_NO_PROTOTYPES", None)
        .warnings(false);

    for rel in sqlcipher_src::LIBTOMCRYPT_SOURCES {
        ltc.file(dir.join(rel));
    }
    ltc.compile("unisync_tomcrypt");

    // 2. Compile SQLCipher 4 amalgamation with FTS5 + Foreign Keys + libtomcrypt provider
    let mut sc = cc::Build::new();
    sc.file(dir.join(sqlcipher_src::SOURCE_FILE))
        .include(dir)
        .include(&ltc_inc)
        .define("SQLITE_CORE", None)
        .define("SQLITE_HAS_CODEC", None)
        .define("SQLCIPHER_CRYPTO_LIBTOMCRYPT", None)
        .define("SQLITE_EXTRA_INIT", Some("sqlcipher_extra_init"))
        .define("SQLITE_EXTRA_SHUTDOWN", Some("sqlcipher_extra_shutdown"))
        .define("SQLITE_DEFAULT_FOREIGN_KEYS", Some("1"))
        .define("SQLITE_ENABLE_API_ARMOR", None)
        .define("SQLITE_ENABLE_COLUMN_METADATA", None)
        .define("SQLITE_ENABLE_DBSTAT_VTAB", None)
        .define("SQLITE_ENABLE_FTS3", None)
        .define("SQLITE_ENABLE_FTS3_PARENTHESIS", None)
        .define("SQLITE_ENABLE_FTS5", None)
        .define("SQLITE_ENABLE_JSON1", None)
        .define("SQLITE_ENABLE_RTREE", None)
        .define("SQLITE_ENABLE_STAT4", None)
        .define("SQLITE_THREADSAFE", Some("1"))
        .define("SQLITE_USE_URI", None)
        .define("HAVE_USLEEP", Some("1"))
        .define("HAVE_STDINT_H", Some("1"))
        .define("LTC_NO_TEST", None)
        .define("LTC_NO_ASM", None)
        .warnings(false);

    // Always keep SQLite temporary tables / sort buffers in RAM so decrypted clipboard
    // contents never spill to OS temp files on any platform.
    sc.define("SQLITE_TEMP_STORE", Some("3"));

    if target_os == "windows" {
        sc.define("_POSIX_THREAD_SAFE_FUNCTIONS", None);
        println!("cargo:rustc-link-lib=advapi32");
    } else {
        sc.define("HAVE_LOCALTIME_R", None);
    }

    sc.compile("unisync_sqlcipher");
}
