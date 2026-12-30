fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles)
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("the interface does not compile");
    println!("cargo:rerun-if-changed=lang");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("packaging/windows/shipdeck.ico");
        resource.set_manifest_file("packaging/windows/app.manifest");
        resource.set("ProductName", "Shipdeck");
        resource.set("FileDescription", "Shipdeck");
        resource.set("LegalCopyright", "MIT, Sklpp3r");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=no Windows icon: {e}");
        }
    }
}
