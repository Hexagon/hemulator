#!/bin/bash
# Build script for the test of the Ensoniq AudioPCI

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# Check if NASM is installed
if ! command -v nasm &> /dev/null; then
    echo "Error: NASM assembler is not installed"
    echo "Install with: sudo apt-get install nasm"
    exit 1
fi

# Assemble the boot sector
echo "Assembling audio_pci.asm..."
nasm -f bin audio_pci.asm -o audio_pci.bin

if [ $? -eq 0 ]; then
    SIZE=$(stat -c%s audio_pci.bin 2>/dev/null || stat -f%z audio_pci.bin 2>/dev/null)
    echo "Successfully created audio_pci.bin ($SIZE bytes)"
    
    # Verify boot signature
    if tail -c 2 audio_pci.bin | od -An -tx1 | grep -q "55 aa"; then
        echo "Boot signature verified: 0xAA55"
    else
        echo "Warning: Boot signature not found!"
    fi
else
    echo "Error: Assembly failed"
    exit 1
fi
