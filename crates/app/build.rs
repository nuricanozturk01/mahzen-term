//! Build script: on Windows targets, embed the application icon into the executable (the file icon and the taskbar
//! icon before a window exists). Elsewhere it does nothing. A failure only warns: the program works without an icon.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon/mahzenterm.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/icon/mahzenterm.ico");
    res.set("ProductName", "MahzenTerm");
    res.set("FileDescription", "MahzenTerm - a terminal with depth");
    if let Err(e) = res.compile() {
        println!("cargo:warning=could not embed the Windows icon: {e}");
    }
}
