const COMMANDS: &[&str] = &["authenticate"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .try_build()
        .expect("failed to build biometric-approval plugin permissions");
}
