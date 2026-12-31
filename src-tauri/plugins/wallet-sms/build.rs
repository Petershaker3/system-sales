const COMMANDS: &[&str] = &["sms_status", "request_sms_permission", "set_sms_opt_in", "drain_wallet_sms", "ack_wallet_sms"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .try_build()
        .expect("failed to build wallet-sms plugin permissions");
}
