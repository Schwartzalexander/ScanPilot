fn main() {
    println!("cargo:rerun-if-changed=assets/scanpilot.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/scanpilot.ico")
            .set("ProductName", "ScanPilot")
            .set("FileDescription", "ScanPilot - Local PDF Inbox Assistant")
            .set("OriginalFilename", "ScanPilot.exe")
            .set("LegalCopyright", "ScanPilot contributors");
        resource
            .compile()
            .expect("Failed to compile ScanPilot Windows resources");
    }
}
