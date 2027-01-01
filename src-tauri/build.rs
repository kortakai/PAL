use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=src/discord_presence.rs");
    println!("cargo:rerun-if-changed=../manifests/shadows-stable.json");
    println!("cargo:rerun-if-changed=../manifests/reforged-client.json");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let source_path = manifest_dir.join("src/lib.rs");
    let mut source = fs::read_to_string(&source_path)
        .expect("Unable to read src/lib.rs")
        .replace("\r\n", "\n")
        .replace('\r', "\n");

    for (old, new) in [
        (
            "include_str!(\"../../manifests/shadows-stable.json\")",
            "include_str!(concat!(std::env!(\"CARGO_MANIFEST_DIR\"), \"/../manifests/shadows-stable.json\"))",
        ),
        (
            "include_str!(\"../../manifests/reforged-client.json\")",
            "include_str!(concat!(std::env!(\"CARGO_MANIFEST_DIR\"), \"/../manifests/reforged-client.json\"))",
        ),
    ] {
        source = source.replace(old, new);
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("patched_lib.rs"), source).expect("Unable to write patched library");

    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[
        "hash_file",
        "check_shadows_install",
        "repair_shadows_install",
        "reforged_addon_catalog",
        "reforged_addon_list",
        "reforged_addon_install",
        "reforged_addon_remove",
        "reforged_browser_addon_manifest",
        "reforged_browser_addon_read",
        "reforged_addon_import",
        "reforged_addon_update_all",
        "reforged_platform",
        "reforged_browser_pause",
        "reforged_browser_rate",
        "reforged_browser_set_storage",
        "reforged_browser_storage",
        "reforged_browser_cleanup",
        "reforged_browser_status",
        "reforged_browser_download",
        "reforged_browser_read",
        "check_reforged_install",
        "check_reforged_manifest_update",
        "repair_reforged_install",
        "prepare_reforged_launch",
        "detect_local_minecraft_profile",
        "detect_local_reforged_account",
        "set_reforged_install_dir",
        "fetch_text",
        "api_request_json",
        "oauth_login",
        "oauth_refresh",
        "mud_terminal_connect",
        "mud_terminal_send",
        "mud_terminal_disconnect",
        "discord_presence_enabled",
        "set_discord_presence_enabled",
        "set_kalismor_presence",
        "reforged_presence_active",
        "set_reforged_presence_details",
        "check_game_server_status",
        "open_minecraft_launcher",
        "open_reforged_client",
        "launch_placeholder"
    ]))).expect("Unable to build launcher permissions");
}
