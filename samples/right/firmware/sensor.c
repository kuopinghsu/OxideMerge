#include <stdint.h>
#define SAMPLES 64
static uint16_t samples[SAMPLES];
static uint32_t next;
uint32_t sensor_scale = 3000;
static void init(void) { next = 0; }
void sensor_start(void) { init(); }
void sensor_put(uint16_t raw) { samples[next++ % SAMPLES] = raw; }
uint32_t sensor_mean(void) {
    uint32_t sum = 0;
    for (int i = 0; i < SAMPLES; i++) sum += samples[i];
    return sum * sensor_scale / (SAMPLES * 4096u);
}
uint32_t sensor_peak(void) {
    uint32_t top = 0;
    for (int i = 0; i < SAMPLES; i++) if (samples[i] > top) top = samples[i];
    return top;
}
