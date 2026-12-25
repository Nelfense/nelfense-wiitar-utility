fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico").set("ProductName", "Nelfense Wiitar Utility").set("FileDescription", "Nelfense Wiitar Utility");
    if let Err(e) = r.compile() {
        println!("cargo:warning=could not add the exe icon: {e}");
    }
}
