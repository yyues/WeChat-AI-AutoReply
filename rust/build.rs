fn main() {
    #[cfg(feature = "desktop")]
    {
        let attributes = tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                "window_minimize",
                "window_toggle_maximize",
                "window_close",
                "window_start_drag",
            ]),
        );
        tauri_build::try_build(attributes).expect("failed to run tauri-build");
    }
}
