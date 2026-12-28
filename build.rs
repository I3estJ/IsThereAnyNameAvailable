fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::path::Path::new("assets/icon.ico").exists() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico").set("ProductName", "Usage Orb").set("FileDescription", "Usage Orb");
        // The icon is a nicety. Without the Windows SDK tools the program still builds.
        if let Err(error) = resource.compile() {
            println!("cargo:warning=built without an icon: {error}");
        }
    }
}
