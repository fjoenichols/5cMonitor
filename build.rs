fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("assets/icon.ico", "1")
        .set("ProductName", "5cMonitor")
        .set("FileDescription", "5cMonitor")
        .set("OriginalFilename", "5cMonitor.exe");
    res.compile().expect("embedding the icon and version info");
}
