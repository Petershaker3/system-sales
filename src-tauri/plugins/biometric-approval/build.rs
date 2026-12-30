const COMMANDS: &[&str] = &["ensure_approver_key", "sign_challenge"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .try_build()
        .expect("failed to build biometric-approval plugin permissions");
}
