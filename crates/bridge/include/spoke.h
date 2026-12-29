#ifndef SPOKE_H_INCLUDED
#define SPOKE_H_INCLUDED
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Constant ASCII build identifier. Borrowed, never pass to spoke_free. */
const char *spoke_build(void);
/* UTF-8, NUL-terminated input strings are borrowed for the duration of the
 * call. Use a worker thread. Callers own non-null spoke_call results and must release
 * each once with spoke_free. A failed open returns zero. IDs are per handle. */
uint64_t spoke_open(const char *directory, const char *key_base64);
/* Same arguments and result as spoke_open, but real mailboxes only. Sample
 * mailboxes left in an older profile stay on disk, unopened and unchanged. They
 * are absent from every command, and the sample command fails. Apps use this.
 * spoke_open is for isolated checks and explicit sample databases. */
uint64_t spoke_open_connected(const char *directory, const char *key_base64);
char *spoke_call(uint64_t handle, uint64_t request_id, const char *json);
void spoke_cancel(uint64_t handle, uint64_t request_id);
/* At final quit only. Zero means the engine is busy. Retry later.
 * One means no new deliveries can start on this handle. Does not close it. */
uint8_t spoke_try_stop_delivery(uint64_t handle);
void spoke_close(uint64_t handle);
void spoke_free(char *result);
#ifdef __cplusplus
}
#endif
#endif
