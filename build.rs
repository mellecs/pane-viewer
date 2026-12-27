//! Icon and version information of the Windows executable.

fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Pane Viewer")
            .set("FileDescription", "Pane Viewer")
            .set("LegalCopyright", "GPL-3.0-or-later");
        if let Err(e) = res.compile() {
            println!("cargo::error=could not build the Windows resource: {e}");
        }
    }
}
