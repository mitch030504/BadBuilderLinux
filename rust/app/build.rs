fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The Windows build requests elevation, as the original's app.manifest does: formatting needs
    // exclusive volume locks. Linux runs unprivileged and uses the scoped sudo helper.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_manifest::embed_manifest_file("windows/app.manifest")?;
    }
    println!("cargo:rerun-if-changed=windows/app.manifest");
    // Like MSBuild's SourceRevisionId: an explicit revision wins over asking git.
    let explicit = std::env::var("SourceRevisionId")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let revision = explicit.or_else(|| {
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
    });
    let version = match revision {
        Some(revision) => format!("{}+{revision}", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_owned(),
    };
    println!("cargo:rustc-env=BADBUILDER_VERSION={version}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-env-changed=SourceRevisionId");
    Ok(())
}
