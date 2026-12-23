#include "pump.h"

/* Runs the pump at the speed asked for, no faster than its limit. */
int pump_speed(int asked, int limit)
{
    return asked > limit ? limit : asked;
}
