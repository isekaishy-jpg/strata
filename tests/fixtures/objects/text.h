/* `snprintf`: Microsoft's header has it as code around what `ucrtbase.dll` has, MinGW's as a function of a
   library of its own. */
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#ifndef _MSC_VER
static int c99(char *out, size_t size, const char *format, ...) {
    va_list args;
    va_start(args, format);
    int n = __stdio_common_vsprintf(2, out, size, format, 0, args);
    va_end(args);
    return n;
}
#define snprintf c99
#endif
