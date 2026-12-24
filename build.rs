fn main() {
    println!("cargo:rerun-if-changed=assets/valset.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/valset.ico")
        .set("CompanyName", "yksaionara")
        .set("FileDescription", "valset - VALORANT tracker and settings saver")
        .set("ProductName", "valset")
        .set("OriginalFilename", "valset.exe")
        .set("LegalCopyright", "Fan project, not made or endorsed by Riot Games");
    r.compile().expect("resources");
}
