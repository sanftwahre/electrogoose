fn main() {
    println!("cargo:rerun-if-changed=assets/app/windows/app.rc");
    println!("cargo:rerun-if-changed=assets/app/windows/electro-goose.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile_for("assets/app/windows/app.rc", ["elgo"], embed_resource::NONE)
            .manifest_required()
            .expect("could not embed the elgo application icon");
    }
}
