//! Gives boo-gui.exe Boo's icon and version info, so Explorer, the taskbar
//! and the installer's shortcuts show it. Other targets need nothing.

fn main() {
    let icon = "../../packaging/windows/boo.ico";
    println!("cargo:rerun-if-changed={icon}");
    println!("cargo:rerun-if-env-changed=BOO_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon(icon).set("ProductName", "Boo").set("FileDescription", "Boo");
    // Releases stamp their version through BOO_VERSION; the crate says 0.1.0.
    if let Ok(version) = std::env::var("BOO_VERSION") {
        resource.set("ProductVersion", &version).set("FileVersion", &version);
    }
    if let Err(error) = resource.compile() {
        panic!("cannot embed the icon in boo-gui.exe: {error}");
    }
}
