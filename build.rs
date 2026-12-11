fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/app_icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app_icon.ico");
        res.set("FileDescription", "daX");
        res.set("ProductName", "daX");
        res.set("OriginalFilename", "dax.exe");
        res.set("InternalName", "dax");
        res.compile()
            .expect("Failed to compile Windows icon and version resources");
    }
}
