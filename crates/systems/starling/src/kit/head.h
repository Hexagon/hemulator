/* The library of the Starling-16 for C. Made by `starling new`. */
#ifndef STARLING_H
#define STARLING_H

/* A number with 16 bits behind the point */
typedef int fixed;
#define FIXED(number) ((fixed)((number) * 65536))

/* A value that is not given, such as the color behind a text */
#define NONE ((int)0x80000000)

