fn main() {
    println!("cargo::rerun-if-changed=assets/zipline.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/zipline.ico");
        res.set("ProductName", "Zipline");
        res.set("FileDescription", "Zipline");
        res.compile().expect("the program icon should embed");
    }
}
