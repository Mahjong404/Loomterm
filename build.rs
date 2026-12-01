//! Embeds the application icon on Windows.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons");
    embed_resource::compile(
        "assets/icons/elyterminal.rc",
        embed_resource::ParamsIncludeDirs(["assets/icons"]),
    )
    .manifest_required()
    .expect("build: the icon did not go into the Windows executable");
}
