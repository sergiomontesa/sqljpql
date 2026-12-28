fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icono.ico");
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icono.ico");
        res.compile()
            .expect("no se pudo incrustar assets/icono.ico en el ejecutable");
    }
}
