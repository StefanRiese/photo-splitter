// Embeds assets/icon.ico into the Windows executables so Explorer shows the icon.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // build.rs runs on the host; check the *target* OS.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/icon.ico");
            res.set("ProductName", "photo-splitter");
            res.set("FileDescription", "Split scanned photos");
            res.compile().expect("failed to embed Windows icon");
        }
    }
}
