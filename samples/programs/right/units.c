/* Prints a table of pressures in bar, in psi and in kPa. The same source is built for Windows and macOS. */
#ifdef _WIN32
__declspec(dllimport) void *GetStdHandle(unsigned long);
__declspec(dllimport) int WriteFile(void *, const void *, unsigned long, unsigned long *, void *);
__declspec(dllimport) void ExitProcess(unsigned int);
static void write_text(const char *text, unsigned long length) {
    unsigned long written;
    WriteFile(GetStdHandle((unsigned long)-11), text, length, &written, 0);
}
#else
#include <unistd.h>
static void write_text(const char *text, unsigned long length) { (void)!write(1, text, length); }
#endif

const char banner[] = "units 1.1\n";
static const char equals[] = " bar = ", psi_end[] = " psi = ", kpa_end[] = " kPa\n";
int rows_printed;

/* Thousandths of a bar to hundredths of a psi. */
__attribute__((noinline)) int to_psi(int millibar) { return (int)(millibar * 145038LL / 100000); }

/* Thousandths of a bar to kilopascals. */
__attribute__((noinline)) int to_kpa(int millibar) { return millibar / 10; }

static __attribute__((noinline)) void write_number(int value) {
    char text[12];
    int at = sizeof text;
    do { text[--at] = (char)('0' + value % 10); value /= 10; } while (value > 0);
    write_text(text + at, sizeof text - (unsigned long)at);
}

static __attribute__((noinline)) void write_row(int bar) {
    int psi = to_psi(bar * 1000);
    write_number(bar); write_text(equals, sizeof equals - 1);
    write_number(psi / 100); write_text(psi_end, sizeof psi_end - 1);
    write_number(to_kpa(bar * 1000)); write_text(kpa_end, sizeof kpa_end - 1);
    rows_printed++;
}

int main(void) {
    write_text(banner, sizeof banner - 1);
    for (int bar = 1; bar <= 8; bar++) write_row(bar);
#ifdef _WIN32
    ExitProcess(0);
#endif
    return 0;
}
