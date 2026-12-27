#ifndef UNISYNC_FFI_H
#define UNISYNC_FFI_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Hardware Keychain secret vault callbacks for iOS (load/save raw CBOR secret bytes).
// load_cb returns: 0 = found (*out_ptr/*out_len populated, freed via free_cb), 1 = not found, <0 = error.
// save_cb returns: 0 = saved, <0 = error.
// Passing NULL for all three callbacks clears any previously registered Keychain vault.
typedef int32_t (*unisync_keychain_load_cb)(uint8_t **out_ptr, size_t *out_len);
typedef int32_t (*unisync_keychain_save_cb)(const uint8_t *data, size_t len);
typedef void (*unisync_keychain_free_cb)(uint8_t *ptr, size_t len);
char *unisync_ffi_register_keychain_vault(unisync_keychain_load_cb load_cb,
                                          unisync_keychain_save_cb save_cb,
                                          unisync_keychain_free_cb free_cb);

// Returned JSON strings belong to the caller. Release them with unisync_ffi_free_string.
char *unisync_ffi_start_engine(const char *data_dir, const char *device_name);
char *unisync_ffi_start_ios(const char *data_dir, const char *device_name, uint16_t port);

enum {
    UNISYNC_IOS_EVENT_CHANGED = 0,
    UNISYNC_IOS_EVENT_REMOTE_PASTE = 1,
    UNISYNC_IOS_EVENT_PAIRING_COMPLETED = 2
};
// Called on an engine thread. item_id is borrowed for the duration of the call.
// Copy it before returning, and do not call the bridge back on that thread.
typedef void (*unisync_ios_event_callback)(uint8_t kind, const char *item_id);
char *unisync_ffi_start_ios_with_events(const char *data_dir, const char *device_name,
                                        uint16_t port, unisync_ios_event_callback callback);
// Starts the iOS engine with an explicit low_memory flag (e.g. Share Extension Jetsam cap).
char *unisync_ffi_start_ios_with_options(const char *data_dir, const char *device_name,
                                         uint16_t port, unisync_ios_event_callback callback,
                                         bool low_memory);
char *unisync_ffi_stop_engine(void);
char *unisync_ffi_get_status(void);
char *unisync_ffi_workspace(const char *operation, const char *args_json);
char *unisync_ios_get_clipboard_download_policy(void);
char *unisync_ios_set_clipboard_download_policy(const char *mode, uint64_t limit_bytes,
                                                bool apply_to_circle);
char *unisync_ios_keep_clipboard_item_offline(const char *id);
char *unisync_ios_clipboard_delivery_status(const char *id);
// Rebase references in a migrated copy before starting an engine, with its owner lock held.
char *unisync_ios_rebase_clipboard_paths(const char *legacy_path, const char *shared_path);
char *unisync_ffi_refresh_connectivity(void);
char *unisync_ffi_search_items(const char *query, bool pinned_only, uint32_t limit);
char *unisync_ffi_search(const char *query, bool pinned_only, uint32_t limit);

char *unisync_ffi_capture_text(const char *text, const char *html, const char *source_app);
// input_json has text, optional html and base64 rtf, and advertised formats.
char *unisync_ffi_capture_ios_text(const char *input_json);
// input_json has mime_type, optional base64 thumbnail, and advertised formats.
char *unisync_ffi_capture_ios_image(const uint8_t *bytes, size_t size, const char *input_json);
// input_json has paths and advertised formats.
char *unisync_ffi_capture_ios_files(const char *input_json);
char *unisync_ffi_cleanup_ios_clipboard_imports(void);
char *unisync_ffi_item_text(const char *item_id);
// out_path is a staging directory for file records and a destination file for images.
char *unisync_ffi_materialize_item(const char *item_id, const char *out_path);
char *unisync_ffi_set_pinned(const char *item_id, bool pinned);
char *unisync_ffi_delete_item(const char *item_id, bool local_only);
char *unisync_ffi_restore_item(const char *item_id);
char *unisync_ffi_promote_item(const char *item_id);
char *unisync_ffi_edit_text(const char *item_id, const char *new_text, const char *new_html);
char *unisync_ffi_set_tags(const char *item_id, const char *tags_json);
char *unisync_ffi_set_ocr_text(const char *item_id, const char *ocr_text);
char *unisync_ffi_set_device_name(const char *device_name);

char *unisync_ffi_start_pairing(bool qr_mode);
char *unisync_ffi_offer_ios_pin(void);
void unisync_ffi_cancel_ios_pin(void);
char *unisync_ffi_join_ios_pin(const char *address, const char *pin);
char *unisync_ffi_pair_with_qr(const char *uri);
char *unisync_ffi_pairing_join_details(const char *uri);
char *unisync_ffi_join_with_pin(const char *address, const char *pin, bool replace_circle, const char *circle);
char *unisync_ffi_join_with_qr(const char *uri, bool replace_circle, const char *circle);
char *unisync_ffi_request_nearby_pairing(const char *device_id);
char *unisync_ffi_respond_to_nearby_pairing(const char *request_id, bool approve);
char *unisync_ffi_revoke_device(const char *device_id, const char *reason);
char *unisync_ffi_configure_relay(const char *url, const char *token);

char *unisync_ffi_send_files(const char *peer_id, const char *paths_json, const char *note);
char *unisync_ffi_list_transfers(void);
char *unisync_ffi_accept_transfer(const char *transfer_id, const char *save_dir);
char *unisync_ffi_decline_transfer(const char *transfer_id, const char *reason);
char *unisync_ffi_cancel_transfer(const char *transfer_id, const char *reason);
char *unisync_ffi_configure_transfers(bool auto_accept, const char *download_dir);
char *unisync_ffi_check_for_updates(const char *feed_url);

// Ephemeral Cross-Device OTP Bridge & Smart Views
char *unisync_ffi_capture_otp(const char *input_json);
char *unisync_ffi_consume_otp(const char *item_id, bool burn);
char *unisync_ffi_dismiss_otp(const char *item_id, bool suppress_sender);
char *unisync_ffi_list_active_otps(void);
char *unisync_ffi_get_otp_config(void);
char *unisync_ffi_set_otp_config(const char *config_json);
char *unisync_ffi_smart_lens_counts(void);

void unisync_ffi_free_string(char *ptr);

#ifdef __cplusplus
}
#endif
#endif
