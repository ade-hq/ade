// Inject a measurement script into this process's ADE WebKit view.
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <webkit2/webkit2.h>

static void measurement(WebKitUserContentManager *manager,
                        WebKitJavascriptResult *result, gpointer data) {
    (void)manager;
    (void)data;
    char *line = jsc_value_to_string(webkit_javascript_result_get_js_value(result));
    puts(line);
    fflush(stdout);
    g_free(line);
}

void webkit_web_view_load_uri(WebKitWebView *view, const gchar *uri) {
    void (*load_uri)(WebKitWebView *, const gchar *) =
        dlsym(RTLD_NEXT, "webkit_web_view_load_uri");
    const char *path = getenv("ADE_RESEARCH_SCRIPT");
    if (path && (g_str_has_prefix(uri, "tauri:") || g_str_has_prefix(uri, "http://tauri.localhost"))) {
        gchar *script_text = NULL;
        if (g_file_get_contents(path, &script_text, NULL, NULL)) {
            WebKitUserContentManager *manager = webkit_web_view_get_user_content_manager(view);
            if (webkit_user_content_manager_register_script_message_handler(manager, "adeResearch")) {
                g_signal_connect(manager, "script-message-received::adeResearch",
                                 G_CALLBACK(measurement), NULL);
                WebKitUserScript *script = webkit_user_script_new(
                    script_text, WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
                    WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
                webkit_user_content_manager_add_script(manager, script);
                webkit_user_script_unref(script);
            }
            g_free(script_text);
        }
    }
    load_uri(view, uri);
}
