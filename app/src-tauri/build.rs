fn main() {
    println!("cargo:rerun-if-changed=../../ui/dist");
    println!("cargo:rerun-if-changed=platform/windows/ade.manifest");
    // The app's Windows manifest (platform contract 9.4). Card W3 owns the file; tauri-build embeds
    // it when the target is Windows and ignores it elsewhere.
    let windows = tauri_build::WindowsAttributes::new()
        .app_manifest(include_str!("platform/windows/ade.manifest"));
    let attributes = tauri_build::Attributes::new().windows_attributes(windows);
    if let Err(error) = tauri_build::try_build(attributes) {
        println!("{error:#}");
        std::process::exit(1);
    }
}
