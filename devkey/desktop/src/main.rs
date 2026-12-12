#[cfg(target_os = "macos")]
fn main() -> impl std::process::Termination {
    use nsh_platform_macos as platform;
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<devkey_desktop::App>()),
        platform::AppOptions {
            title: "DevKey".to_owned(),
            size: (540, 790),
            ..Default::default()
        },
    )
}
#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This desktop client targets macOS. Run cargo test --lib for headless checks.")
}
