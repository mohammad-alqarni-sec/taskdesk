//! Embeds the icon, version information and application manifest.

fn main() {
    println!("cargo:rerun-if-changed=assets/taskdesk.ico");
    println!("cargo:rerun-if-changed=assets/taskdesk.manifest");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/taskdesk.ico")
        .set_manifest_file("assets/taskdesk.manifest")
        .set("ProductName", "TaskDesk")
        .set("FileDescription", "TaskDesk");
    res.compile().expect("embed Windows resources");
}
