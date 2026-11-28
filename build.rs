//! Bettet unter Windows Icon und Versionsinfo in die Exe ein.

fn main() {
    println!("cargo:rerun-if-changed=assets/tftp-ng.ico");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/tftp-ng.ico")
            .set("ProductName", "tftp-NG")
            .set(
                "FileDescription",
                "tftp-NG – TFTP/HTTP/Syslog/DHCP-PXE-Server",
            )
            .set("CompanyName", "R. Trunk")
            .set("LegalCopyright", "© 2026 R. Trunk – MIT OR Apache-2.0");
        // Ohne Resource-Compiler (rc.exe / llvm-rc) trotzdem bauen – nur ohne Icon.
        if let Err(e) = res.compile() {
            println!("cargo:warning=Exe-Icon nicht eingebettet: {e}");
        }
    }
}
