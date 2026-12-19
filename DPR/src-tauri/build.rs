fn main() {
    let lib_path = format!(
        "{}/static-lib/{}",
        std::env::var("CARGO_MANIFEST_DIR").unwrap(),
        std::env::var("TARGET").unwrap()
    );
    println!("cargo:rustc-link-search={lib_path}");
    println!("cargo:rustc-link-lib=z");
    println!("cargo:rerun-if-changed={lib_path}");

    // 渲染入口是一大串 async fn（`render_main` 等），debug 构建的状态机很大；
    // Windows 默认主线程栈只有 1 MB，轮询时会把栈顶爆掉（0xC00000FD / has overflowed its stack）。
    // 把主线程栈预留放大到 16 MB，其它进程不受影响。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }

    tauri_build::build();
}
