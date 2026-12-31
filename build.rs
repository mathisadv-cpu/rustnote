fn main() {
    println!("cargo:rerun-if-changed=assets");
    let v = std::env::var("CARGO_PKG_VERSION").unwrap();
    let macros = [
        format!("VER_STR=\"{v}\""),
        format!("VER_NUM={},0", v.split('-').next().unwrap().replace('.', ",")),
    ];
    embed_resource::compile("assets/app.rc", &macros).manifest_required().unwrap();
}
