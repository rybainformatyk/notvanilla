//! Ikona i opis pliku widoczne w Eksploratorze Windows.

fn main() {
    println!("cargo::rerun-if-changed=assets/notvanilla.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/notvanilla.ico")
        .set("ProductName", "NotVanilla")
        .set("FileDescription", "NotVanilla")
        .set("CompanyName", "Pineapple");
    if let Err(error) = resource.compile() {
        // Bez narzędzi systemu Windows program powstanie, tylko bez ikony pliku.
        println!("cargo::warning=brak ikony pliku: {error}");
    }
}
