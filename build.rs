fn main() {
    println!("cargo:rerun-if-changed=assets/hub.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/hub.ico")
            .set("ProductName", "Hub de Projetos")
            .set("FileDescription", "Hub de Projetos")
            .compile()
            .expect("Incorporar ícone e versão do aplicativo Windows");
    }
}
