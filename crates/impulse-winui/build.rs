//! Give the program its icon and version, as Windows shows them.

fn main() {
    let icon = "../../src-tauri/icons/icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    tauri_winres::WindowsResource::new()
        .set_icon_with_id(icon, "1")
        .set("ProductName", "Impulse")
        .set("FileDescription", "Impulse")
        .compile()
        .expect("add the icon and version");
}
