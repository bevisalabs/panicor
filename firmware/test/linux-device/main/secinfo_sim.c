/* secinfo.h for the Linux build: no eFuses. PANICOR_SIM_TAMPER_MARKER (a file path): while
 * the file exists, the eFuse tamper marker counts as set. */
#include <stdlib.h>
#include <unistd.h>

#include "pc_app.h"
#include "secinfo.h"

bool secinfo_tamper_marker(void)
{
    const char *p = getenv("PANICOR_SIM_TAMPER_MARKER");
    return p && access(p, F_OK) == 0;
}

uint16_t secinfo_flags(void)
{
    return secinfo_tamper_marker() ? PC_STATE_FLAG_TAMPER_MARKER : 0;
}
