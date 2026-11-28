//! Windows: give strainvue.exe its icon (shown in Explorer, the taskbar and Start).
fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/strainvue.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/strainvue.ico");
        res.set("ProductName", "StrainVue");
        res.set("FileDescription", "StrainVue");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
