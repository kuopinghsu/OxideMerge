#include "pump.h"

/* Runs the pump at the speed asked for, no faster than its limit. */
int pump_speed(int asked, int limit)
{
    if (asked < 0)
        return 0;
    return asked > limit ? limit : asked;
}
