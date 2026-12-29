#ifndef V2DPI_PROFILE_H
#define V2DPI_PROFILE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    char *outbound;
    char *name;
    char *error;
} V2DPIParsedServer;

// Input is borrowed for the call. Release each returned string with v2dpi_free_string.
V2DPIParsedServer v2dpi_parse_link(const uint8_t *link, size_t length);
char *v2dpi_subscription_links(const uint8_t *text, size_t length);
char *v2dpi_outbound_identity(const uint8_t *json, size_t length);
char *v2dpi_finder_source_text(const uint8_t *json, size_t length);
// Returns NULL when valid, otherwise a message owned by the caller.
char *v2dpi_finder_source_error(const uint8_t *text, size_t length);
char *v2dpi_wireguard_error(const uint8_t *text, size_t length);
char *v2dpi_proton(const uint8_t *text, size_t length);
char *v2dpi_serverless_builtin(const uint8_t *json, size_t length);
bool v2dpi_uses_exit(const uint8_t *json, size_t length, const char *tag);
void v2dpi_free_string(char *text);

#endif
