fn main() {
    println!("cargo::rerun-if-changed=assets/luvea.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/luvea.ico");
        res.set("ProductName", "Luvea");
        res.set("FileDescription", "Luvea");
        res.compile().expect("the program icon should embed");
    }
}
