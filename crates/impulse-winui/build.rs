//! Give the program its icon and version, as Windows shows them, and its
//! runtime.

fn main() {
    let icon = "../../src-tauri/icons/icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    println!("cargo:rerun-if-changed=build.rs");
    tauri_winres::WindowsResource::new()
        // The number that the program asks for.
        .set_icon_with_id(icon, "1")
        .set("ProductName", "Impulse")
        .set("FileDescription", "Impulse")
        .compile()
        .expect("add the icon and version");
    #[cfg(feature = "bundled")]
    windows_reactor_setup::as_self_contained();
}
