fn main() {
    tauri_build::build();

    // Tauri 只把 Windows 资源链接到 bins，lib 单元测试默认没有 manifest。
    // 把资源目录提供给测试目标，由 lib.rs 中的 test-only 链接属性引用，
    // 避免影响 DeepTutorMCP 或其他普通库目标。
    #[cfg(target_os = "windows")]
    {
        let out_dir =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("构建脚本缺少 OUT_DIR"));
        let resource = out_dir.join("libresource.a");
        if resource.is_file() {
            println!("cargo:rustc-link-search=native={}", out_dir.display());
            println!("cargo:rerun-if-changed={}", resource.display());
        }
    }
}
