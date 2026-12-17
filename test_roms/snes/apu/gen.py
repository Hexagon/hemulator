import math, random, struct, sys, os

def clamp16(v): return max(-32768, min(32767, v))
def s16(v):
    v &= 0xFFFF
    return v - 0x10000 if v & 0x8000 else v

def dec_sample(nib, shift, filt, p1, p2raw):
    # p1 = previous doubled sample, p2raw = second previous doubled sample
    s = nib
    s = (s << shift) >> 1
    if shift >= 13: s = -2048 if nib < 0 else 0
    p2 = p2raw >> 1
    if filt == 1: s += (p1 >> 1) + ((-p1) >> 5)
    elif filt == 2: s += p1 - p2 + (p2 >> 4) + ((p1 * -3) >> 6)
    elif filt == 3: s += p1 - p2 + ((p1 * -13) >> 7) + ((p2 * 3) >> 4)
    s = clamp16(s)
    return s16(s * 2)

def encode_block(samples, p1, p2, end=False, loop=False, force=None):
    best = None
    opts = [force] if force else [(f, sh) for f in range(4) for sh in range(13)]
    for f, sh in opts:
        q1, q2 = p1, p2; nibs = []; err = 0
        for t in samples:
            bn, bd, be = 0, 0, None
            for n in range(-8, 8):
                d = dec_sample(n, sh, f, q1, q2)
                e = abs(d - t * 2)
                if be is None or e < be: bn, bd, be = n, d, e
            nibs.append(bn); err += be * be
            q2, q1 = q1, bd
        if best is None or err < best[0]: best = (err, f, sh, nibs, q1, q2)
    _, f, sh, nibs, q1, q2 = best
    hdr = (sh << 4) | (f << 2) | (2 if loop else 0) | (1 if end else 0)
    data = bytes([hdr]) + bytes(((nibs[i*2] & 15) << 4) | (nibs[i*2+1] & 15) for i in range(8))
    return data, q1, q2

def encode(samples, loop_block=None, raw_blocks=None):
    # samples: list of ints (15-bit range), length multiple of 16
    out = b''; p1 = p2 = 0
    nb = len(samples) // 16
    for b in range(nb):
        end = b == nb - 1
        force = raw_blocks.get(b) if raw_blocks else None
        blk, p1, p2 = encode_block(samples[b*16:(b+1)*16], p1, p2, end, loop_block is not None, force)
        out += blk
    return out

def wave(kind, n, amp=12000, seed=1):
    rnd = random.Random(seed)
    if kind == 'sine': return [int(amp * math.sin(2*math.pi*i/n)) for i in range(n)]
    if kind == 'saw': return [int(amp * (2*i/n - 1)) for i in range(n)]
    if kind == 'square': return [amp if i < n//2 else -amp for i in range(n)]
    if kind == 'noise': return [int(rnd.uniform(-amp, amp)) for i in range(n)]
    if kind == 'pluck':
        return [int(amp * math.exp(-i/200) * math.sin(2*math.pi*i/23) + amp*0.3*math.sin(2*math.pi*i/7)) for i in range(n)]
    if kind == 'loud':  # near full scale to provoke clamping in filters
        return [int(16380 * math.sin(2*math.pi*i/n)) for i in range(n)]

PLAYER_ORG = 0x0200
def player():
    # see thread notes; table pointer in $00/$01
    code = []
    lab = {}
    fix = []
    def emit(*b): code.extend(b)
    def L(n): lab[n] = PLAYER_ORG + len(code)
    def br(op, n, pre=()):
        code.extend(pre); code.append(op); fix.append((len(code), n)); code.append(0)
    L('start'); emit(0x8D, 0x00)          # MOV Y,#0
    L('loop');  emit(0xF7, 0x10)          # MOV A,[$00]+Y
    br(0xF0, 'nowait')                    # BEQ nowait
    emit(0xC4, 0x12)                      # MOV $02,A
    L('wait'); emit(0xE4, 0xFD)           # MOV A,$FD
    br(0xF0, 'wait')                      # BEQ wait
    code.extend([0x6E, 0x12]); fix.append((len(code), 'wait')); code.append(0)  # DBNZ $02,wait
    L('nowait'); emit(0x3A, 0x10)         # INCW $00
    emit(0xF7, 0x10)                      # MOV A,[$00]+Y
    emit(0x68, 0xFF)                      # CMP A,#$FF
    br(0xF0, 'end')
    emit(0xC4, 0xF2)                      # MOV $F2,A
    emit(0x3A, 0x10)                      # INCW $00
    emit(0xF7, 0x10)                      # MOV A,[$00]+Y
    emit(0xC4, 0xF3)                      # MOV $F3,A
    emit(0x3A, 0x10)                      # INCW $00
    br(0x2F, 'loop')
    L('end'); br(0x2F, 'end')
    for pos, n in fix:
        rel = lab[n] - (PLAYER_ORG + pos + 1)
        assert -128 <= rel < 128
        code[pos] = rel & 0xFF
    return bytes(code)

TABLE = 0x1000
DIR = 0x0300
SAMPLES = 0x2000

def build(name, events, samples, timer_div=0x10, out_dir='.'):
    ram = bytearray(0x10000)
    p = player(); ram[PLAYER_ORG:PLAYER_ORG+len(p)] = p
    # samples: list of (bytes, loop_block_index or None)
    addr = SAMPLES
    for i, (data, lb) in enumerate(samples):
        start = addr; loop = start + 9 * (lb or 0)
        ram[addr:addr+len(data)] = data; addr += len(data)
        struct.pack_into('<HH', ram, DIR + i*4, start, loop)
    assert addr < 0x8000
    tbl = bytearray()
    for d, r, v in events:
        while d > 255:
            tbl += bytes([255, 0x1A, 0]); d -= 255
        tbl += bytes([d, r, v])
    tbl += bytes([0, 0xFF])
    ram[TABLE:TABLE+len(tbl)] = tbl
    struct.pack_into('<H', ram, 0x10, TABLE)
    ram[0] = 0x01  # BRR end block at $0000 for never-keyed voices
    ram[0xF1] = 0x01; ram[0xFA] = timer_div
    ram[0xF2] = 0x6C
    dsp = bytearray(128); dsp[0x6C] = 0x20
    hdr = bytearray(0x100)
    hdr[0:33] = b'SNES-SPC700 Sound File Data v0.30'
    hdr[33] = 26; hdr[34] = 26; hdr[35] = 27; hdr[36] = 30
    struct.pack_into('<H', hdr, 0x25, PLAYER_ORG)
    hdr[0x2A] = 0x02; hdr[0x2B] = 0xEF
    f = hdr + ram + dsp + bytes(64) + bytes(64)
    open(os.path.join(out_dir, name + '.spc'), 'wb').write(f)

def voice(v, reg): return v * 0x10 + reg

def common_samples():
    s = []
    s.append((encode(wave('sine', 32), 0), 0))          # 0 sine loop
    s.append((encode(wave('saw', 64), 0), 0))           # 1 saw loop
    s.append((encode(wave('square', 32), 0), 0))        # 2 square loop
    s.append((encode(wave('noise', 640)), None))        # 3 one-shot noise
    s.append((encode(wave('pluck', 512), 16), 16))      # 4 one-shot w/ loop at block 16 (it's 32 blocks)
    s.append((encode(wave('loud', 48), 0), 0))          # 5 loud loop
    # 6: invalid shifts / forced filters on random data
    raw = {b: (b % 4, 13 + (b % 3)) for b in range(0, 8, 2)}
    raw.update({b: (3, 12) for b in range(1, 8, 2)})
    s.append((encode(wave('noise', 128, amp=16000, seed=7), 0, raw), 0))
    return s

def globals_init(mvol=0x60):
    return [(0, 0x5D, DIR >> 8), (0, 0x0C, mvol), (0, 0x1C, mvol), (0, 0x6C, 0x20)]
