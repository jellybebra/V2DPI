fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        for name in [
            "app.rc",
            "app.manifest",
            "app.ico",
            "tray-black.ico",
            "tray-white.ico",
        ] {
            println!("cargo:rerun-if-changed={name}");
        }
        embed_resource::compile("app.rc", embed_resource::NONE)
            .manifest_required()
            .expect("compile the Windows icons and manifest");
    }
}
