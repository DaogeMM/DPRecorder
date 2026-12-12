fn main() {
    dotenv_build::output(dotenv_build::Config::default()).unwrap();

    // Android 15 起同一份 .so 要在 4 KB / 16 KB 页面的设备上都能加载：ELF 的 LOAD 段必须按
    // 16 KB 对齐，否则系统弹「此应用不符合 16 KB 对齐要求」，16 KB 页面机型上直接加载失败。
    // 这里用 `cargo:rustc-link-arg` 而不是 RUSTFLAGS：它追加在 rustc 自己的链接参数之后，
    // 不会被 `CARGO_TARGET_<TRIPLE>_RUSTFLAGS` 之类的环境变量顶掉。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg=-Wl,-z,max-page-size=16384");
    }
}
