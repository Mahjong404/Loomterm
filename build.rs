//! Embeds the application icon and product version on Windows.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons");
    let numbers = concat!(
        "LOOMTERM_VERSION_NUMBERS=",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    let text = concat!("LOOMTERM_VERSION_TEXT=\"", env!("CARGO_PKG_VERSION"), "\"");
    embed_resource::compile(
        "assets/icons/elyterminal.rc",
        embed_resource::ParamsMacrosAndIncludeDirs([numbers, text], ["assets/icons"]),
    )
    .manifest_required()
    .expect("build: could not embed the Loomterm icon and version");
}
