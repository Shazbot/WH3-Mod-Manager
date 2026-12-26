/* Finds the game's Lua API functions in a mapped executable image by the patterns in api_generated.h. */
#include <stddef.h>
#include <stdint.h>

#define WH3_API_COUNT 67

/* Fills api[] only when every function is found; otherwise returns 0 and names the first failure in error. */
int wh3_resolve_api(const unsigned char *base, uintptr_t api[WH3_API_COUNT], char *error, size_t error_size);
/* The name of api[index]. */
const char *wh3_api_name(int index);
