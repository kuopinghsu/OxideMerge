#include <stdint.h>
#define ADC  (*(volatile uint32_t *)0x40010000)
#define UART (*(volatile uint32_t *)0x40020000)
void sensor_start(void); void sensor_put(uint16_t); uint32_t sensor_mean(void);
const char banner[] = "board 1.0\n";
uint32_t limit = 2500;
static uint32_t alarms;
static void init(void) { UART = 1; alarms = 0; }
static void print(const char *s) { while (*s) UART = (uint32_t)*s++; }
int main(void) {
    init(); sensor_start(); print(banner);
    for (;;) {
        sensor_put((uint16_t)ADC);
        if (sensor_mean() > limit) { alarms++; print("high\n"); }
    }
}
