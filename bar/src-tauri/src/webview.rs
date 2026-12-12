//! WebKit settings shared by the two desktop hosts. Neither needs
//! navigation history, browser storage, media capture or WebGL.

pub(super) fn configure(window: &tauri::WebviewWindow, javascript_markup: Option<bool>) {
    use webkit2gtk::{SettingsExt, WebViewExt};

    let _ = window.with_webview(move |webview| {
        let view = webview.inner();
        let Some(settings) = WebViewExt::settings(&view) else {
            return;
        };

        settings.set_enable_page_cache(false);
        settings.set_enable_back_forward_navigation_gestures(false);
        settings.set_enable_html5_database(false);
        settings.set_enable_html5_local_storage(false);
        settings.set_enable_offline_web_application_cache(false);
        settings.set_enable_webgl(false);
        settings.set_enable_webaudio(false);
        settings.set_enable_media(false);
        settings.set_enable_media_stream(false);
        settings.set_enable_mediasource(false);
        settings.set_enable_encrypted_media(false);
        settings.set_enable_developer_extras(false);
        if let Some(enabled) = javascript_markup {
            settings.set_enable_javascript_markup(enabled);
        }
    });
}
