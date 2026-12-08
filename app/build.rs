//! Вшиває іконку й опис у edit-room.exe (лише під Windows).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico").set("FileDescription", "Edit Room").set("ProductName", "Edit Room");
        if let Err(e) = res.compile() {
            println!("cargo:warning=не вдалося вшити іконку: {e}");
        }
    }
}
