fn main() {
    println!("cargo:rerun-if-changed=assets/quoll.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/quoll.ico");
        resource.set("ProductName", "Quoll");
        resource.set("FileDescription", "Quoll");
        resource.compile().expect("the icon could not be added");
    }
}
