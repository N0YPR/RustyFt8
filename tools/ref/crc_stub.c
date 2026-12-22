// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
/* Boost-free replacement for WSJT-X lib/crc14.cpp and crc13.cpp (boost::augmented_crc).
 * Used only to build the reference ft8code tool for generating test vectors. */
#include <stdint.h>
#include <stdbool.h>

static uint16_t augmented_crc(const unsigned char *d, int len, int width, uint16_t poly) {
    uint16_t top = (uint16_t)(1u << (width - 1));
    uint16_t mask = (uint16_t)((1u << width) - 1);
    uint16_t r = 0;
    for (int i = 0; i < len; i++)
        for (int b = 7; b >= 0; b--) {
            uint16_t bit = (d[i] >> b) & 1;
            uint16_t msb = r & top;
            r = (uint16_t)(((r << 1) | bit) & mask);
            if (msb) r ^= poly;
        }
    return r;
}
short crc14(unsigned char const *data, int length) { return (short)augmented_crc(data, length, 14, 0x2757); }
bool crc14_check(unsigned char const *data, int length) { return !augmented_crc(data, length, 14, 0x2757); }
short crc13(unsigned char const *data, int length) { return (short)augmented_crc(data, length, 13, 0x15D7); }
bool crc13_check(unsigned char const *data, int length) { return !augmented_crc(data, length, 13, 0x15D7); }
