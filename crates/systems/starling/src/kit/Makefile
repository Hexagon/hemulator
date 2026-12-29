# Needs GCC for the 68000 (m68k-elf-gcc or m68k-linux-gnu-gcc) and the program `starling`.
CROSS ?= m68k-elf-
CFLAGS = -m68000 -Os -Wall -Wextra -ffreestanding -fno-builtin -fomit-frame-pointer
OBJECTS = start.o main.o art.o

game.rom: $(OBJECTS) game.ld library.ld library.bin
	$(CROSS)gcc -m68000 -nostdlib -Wl,--build-id=none -T game.ld -o game.elf $(OBJECTS) -lgcc
	$(CROSS)objcopy -O binary game.elf game.bin
	cat library.bin game.bin > game.rom

art.s: art.s16
	starling art art.s16 art.s

%.o: %.c starling.h
	$(CROSS)gcc $(CFLAGS) -c -o $@ $<

%.o: %.s
	$(CROSS)gcc -m68000 -c -o $@ $<

clean:
	rm -f *.o art.s game.elf game.bin game.rom

.PHONY: clean
