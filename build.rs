fn main() {
    let cfg = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", cfg).unwrap();
    // Ícone do executável (aparece no Explorer, na barra de tarefas e no atalho).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Lightning");
        res.set("FileDescription", "Lightning - launcher leve para a biblioteca da Epic Games");
        res.compile().unwrap();
    }
}
