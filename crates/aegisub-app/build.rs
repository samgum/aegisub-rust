fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = "../../assets/icons/aegisub.ico";
        println!("cargo:rerun-if-changed={icon}");
        winresource::WindowsResource::new()
            .set_icon(icon)
            .set("FileDescription", "Aegisub Rust")
            .set("ProductName", "Aegisub Rust")
            .compile()
            .expect("embed Aegisub icon and version information");
    }
}
