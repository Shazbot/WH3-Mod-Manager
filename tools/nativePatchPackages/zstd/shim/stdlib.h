#pragma once
#include <stddef.h>
/* the decoder must not allocate: these link to a trap */
static void*malloc(size_t n){(void)n;return 0;} static void*calloc(size_t a,size_t b){(void)a;(void)b;return 0;} static void free(void*p){(void)p;}
