#!/usr/bin/env python3
"""Make the General MIDI sound bank of Hemulator from FluidR3_GM.sf2.

    python3 packaging/soundfont/make.py FluidR3_GM.sf2 crates/systems/pc/assets/gm.bank

FluidR3 (MIT License) is in the Debian package fluid-soundfont-gm. The bank has
one side of stereo samples, fewer samples over the keyboard and Vorbis
compression; see crates/core/src/midi/soundfont.rs for the format. Needs numpy
and oggenc (vorbis-tools).
"""

import collections
import concurrent.futures
import struct
import subprocess
import sys

import numpy as np

QUALITY = "0"
# The drum kits that General MIDI programs choose from
KITS = [0, 8, 16, 24, 25, 32, 40, 48]
# Semitones that a sample covers at least, if the instrument has so many
SPAN = 9
# Seconds of a sample that does not loop, and of one before its loop
LONGEST = 2.2
LONGEST_DRUM = 1.6
# Samples after the loop, which keep the end of the compressed data away from it
GUARD = 1200
SHORTEST_LOOP = 3000

PAN, ATTENUATION, INSTRUMENT, KEYS, VELOCITIES, SAMPLE, MODES, ROOT = (
    17, 48, 41, 43, 44, 53, 54, 58)
# Fine and coarse
START_LOOP, END_LOOP = (2, 45), (3, 50)

Sample = collections.namedtuple("Sample", "name start end loop loop_end rate key correction link type")


class Bank:
    """The records of a SoundFont, with each zone as a dictionary"""

    def __init__(self, data):
        self.chunks = {}
        for _, at, size in self.riff(data, 12, len(data)):
            for name, start, length in self.riff(data, at + 4, at + size):
                self.chunks[name] = data[start:start + length]
        self.pcm = np.frombuffer(self.chunks[b"smpl"], "<i2")
        self.samples = [Sample(self.name(r[0]), *r[1:])
                        for r in struct.iter_unpack("<20sIIIIIBbHH", self.chunks[b"shdr"])][:-1]
        heads = list(struct.iter_unpack("<20sHHHIII", self.chunks[b"phdr"]))
        zones = self.zones(b"pbag", b"pgen")
        self.levels = {}
        self.presets = [(self.name(a[0]), a[2], a[1], zones[a[3]:b[3]])
                        for a, b in zip(heads, heads[1:])]
        heads = list(struct.iter_unpack("<20sH", self.chunks[b"inst"]))
        zones = self.zones(b"ibag", b"igen")
        self.instruments = [(self.name(a[0]), zones[a[1]:b[1]]) for a, b in zip(heads, heads[1:])]

    @staticmethod
    def riff(data, at, end):
        while at < end:
            size = struct.unpack_from("<I", data, at + 4)[0]
            yield data[at:at + 4], at + 8, size
            at += 8 + size + (size & 1)

    @staticmethod
    def name(raw):
        return raw.split(b"\0")[0].decode("latin1")

    def level(self, zone):
        """Loudness in dB of the first half second"""
        number, loops = zone[SAMPLE], zone.get(MODES, 0) & 1
        if (number, loops) not in self.levels:
            sample = self.samples[number]
            start, end = sample.start, min(sample.end, sample.start + sample.rate // 2)
            if loops and end < sample.start + sample.rate // 2:
                start, end = sample.loop, sample.loop_end
            power = np.mean(self.pcm[start:end].astype(np.float64) ** 2)
            self.levels[number, loops] = 10 * np.log10(power + 1)
        return self.levels[number, loops]

    def zones(self, bags, generators):
        bags = [r[0] for r in struct.iter_unpack("<HH", self.chunks[bags])]
        signed = list(struct.iter_unpack("<Hh", self.chunks[generators]))
        return [dict(signed[a:b]) for a, b in zip(bags, bags[1:])]


def pair(v):
    v &= 0xFFFF
    return v & 0xFF, v >> 8


def keys(zone):
    return pair(zone.get(KEYS, 0x7F00))


def velocities(zone):
    return pair(zone.get(VELOCITIES, 0x7F00))


def as_pair(low, high):
    return struct.unpack("<h", bytes([low, high]))[0]


def louder(zone, db):
    """Generator 48 has steps of 0.04 dB"""
    db = max(-8, min(8, db))
    return {**zone, ATTENUATION: zone.get(ATTENUATION, 0) - round(db / 0.04)}


def one_side(zones, level):
    """Without the right side of stereo pairs. The left one goes to the middle and
    gets the power of both."""
    result = []
    for zone in zones:
        pan = zone.get(PAN, 0)
        same = [z for z in zones if keys(z) == keys(zone) and velocities(z) == velocities(zone)
                and z.get(PAN, 0) == -pan]
        if abs(pan) >= 250 and same:
            if pan > 0:
                continue
            both = sum(10 ** (level(z) / 10) for z in (zone, same[0]))
            zone = louder({**zone, PAN: 0}, 10 * np.log10(both) - level(zone))
        result.append(zone)
    return result


def one_velocity(zones):
    """Only the samples for medium velocities, where there are several"""
    result = []
    for zone in zones:
        low, high = velocities(zone)
        others = [z for z in zones if keys(z)[0] <= keys(zone)[1] and keys(zone)[0] <= keys(z)[1]
                  and velocities(z) != (low, high)]
        if any(z[SAMPLE] != zone[SAMPLE] for z in others):
            if not low <= 96 <= high:
                continue
            zone = {k: v for k, v in zone.items() if k != VELOCITIES}
        result.append(zone)
    return result


def fewer_keys(zones, level):
    """Let samples cover more keys"""
    layers = collections.defaultdict(list)
    for zone in zones:
        layers[velocities(zone), zone.get(PAN, 0)].append(zone)
    result = []
    for layer in layers.values():
        layer.sort(key=keys)
        overlap = any(keys(a)[1] >= keys(b)[0] for a, b in zip(layer, layer[1:]))
        if overlap or len(layer) < 3:
            result += layer
            continue
        groups = [[]]
        for zone in layer:
            group = groups[-1]
            # The outermost zones reach keys that are seldom played
            low = max(keys(group[0])[0], 28) if group else 0
            if group and min(keys(zone)[1], 96) - low >= SPAN:
                groups.append([zone])
            else:
                group.append(zone)
        for group in groups:
            # Music does not always keep to the keys of the real instrument
            low = 0 if group is groups[0] else keys(group[0])[0]
            high = 127 if group is groups[-1] else keys(group[-1])[1]
            middle = (max(low, 28) + min(high, 100)) / 2
            best = min(group, key=lambda z: abs(z.get(ROOT, sum(keys(z)) / 2) - middle))
            # As loud as those that it replaces are on average
            usual = np.mean([level(z) - 0.04 * z.get(ATTENUATION, 0) for z in group])
            change = usual - (level(best) - 0.04 * best.get(ATTENUATION, 0))
            result.append(louder({**best, KEYS: as_pair(low, high)}, change))
    return result


def reduce(bank, number, drums):
    zones = bank.instruments[number][1]
    common = {}
    if zones and SAMPLE not in zones[0]:
        common, zones = zones[0], zones[1:]
    zones = [{**common, **z} for z in zones if SAMPLE in z]
    zones = one_side(zones, bank.level)
    zones = one_velocity(zones)
    if not drums:
        zones = fewer_keys(zones, bank.level)
    return zones


def cut(bank, number, loops, drums, moved):
    """The sound of a sample as it is compressed, and its loop"""
    sample = bank.samples[number]
    pcm = bank.pcm[sample.start:sample.end].astype(np.float64)
    if loops:
        first, end = sample.loop - sample.start + moved[0], sample.loop_end - sample.start + moved[1]
        length = end - first
        times = -(-SHORTEST_LOOP // length)
        total = first + length * times + GUARD
        at = np.arange(total)
        at = np.where(at < first, at, first + (at - first) % length)
        return pcm[at], first, first + length * times
    longest = int((LONGEST_DRUM if drums else LONGEST) * sample.rate)
    # What is 60 dB below the loudest is not heard
    block = 256
    level = np.array([np.abs(pcm[i:i + block]).max(initial=0) for i in range(0, len(pcm), block)])
    loud = np.nonzero(level > level.max(initial=0) / 1000)[0]
    end = min(len(pcm), longest, (loud[-1] + 1) * block if len(loud) else 1)
    if end < len(pcm):
        fade = min(end // 3, int(0.4 * sample.rate))
        pcm = pcm[:end].copy()
        pcm[end - fade:] *= np.linspace(1, 0, fade) ** 2
    return pcm, 0, 0


def packets(ogg):
    at, result, rest = 0, [], b""
    while at < len(ogg):
        count = ogg[at + 26]
        sizes = ogg[at + 27:at + 27 + count]
        at += 27 + count
        for size in sizes:
            rest += ogg[at:at + size]
            at += size
            if size < 255:
                result.append(rest)
                rest = b""
    return result


def compress(pcm):
    # The rate only chooses the tables, so all samples share them
    raw = np.clip(np.round(pcm), -32768, 32767).astype("<i2").tobytes()
    ogg = subprocess.run(["oggenc", "-Q", "-r", "-B", "16", "-C", "1", "-R", "44100",
                          "-q", QUALITY, "-o", "-", "-"], input=raw, stdout=subprocess.PIPE, check=True).stdout
    identification, _, setup, *sound = packets(ogg)
    return (identification, setup), sound


def chunk(name, data):
    return name + struct.pack("<I", len(data)) + data + b"\0" * (len(data) & 1)


def bags(zones):
    """Bag and generator records; the order of some generators is fixed"""
    first = {KEYS: 0, VELOCITIES: 1}
    last = {INSTRUMENT: 3, SAMPLE: 3}
    bag, generators = b"", b""
    for zone in zones:
        bag += struct.pack("<HH", len(generators) // 4, 0)
        order = sorted(zone.items(), key=lambda g: (first.get(g[0], last.get(g[0], 2)), g[0]))
        generators += b"".join(struct.pack("<Hh", *g) for g in order)
    return bag + struct.pack("<HH", len(generators) // 4, 0), generators + bytes(4)


def main():
    source, target = sys.argv[1:]
    bank = Bank(open(source, "rb").read())
    presets = [p for p in bank.presets if p[1] == 0 or p[1] == 128 and p[2] in KITS]
    presets.sort(key=lambda p: (p[1], p[2]))

    instruments, instrument_zones = {}, []
    preset_heads, preset_zones = b"", []
    for name, number, program, zones in presets:
        preset_heads += struct.pack("<20sHHHIII", name.encode()[:19], program, number, len(preset_zones), 0, 0, 0)
        common = zones[0] if INSTRUMENT not in zones[0] else {}
        zones = [{**common, **z} for z in zones if INSTRUMENT in z]
        for zone in one_side(zones, lambda z: 0):
            old = zone[INSTRUMENT]
            if old not in instruments:
                instruments[old] = len(instrument_zones)
                instrument_zones.append((bank.instruments[old][0], reduce(bank, old, number == 128)))
            preset_zones.append({**zone, INSTRUMENT: instruments[old]})
    preset_heads += struct.pack("<20sHHHIII", b"EOP", 0, 0, len(preset_zones), 0, 0, 0)

    # A sample is compressed once for each way that it is used
    drums = {i for _, n, _, zones in presets if n == 128 for z in zones if INSTRUMENT in z
             for i in [instruments.get(z[INSTRUMENT])]}
    uses, order = {}, []
    size = collections.Counter()
    for i, (name, zones) in enumerate(instrument_zones):
        for zone in zones:
            moved = tuple(zone.pop(fine, 0) + 32768 * zone.pop(coarse, 0) for fine, coarse in (START_LOOP, END_LOOP))
            use = (zone[SAMPLE], bool(zone.get(MODES, 0) & 1), i in drums, moved)
            if use not in uses:
                uses[use] = len(order)
                order.append((name, use))
            zone[SAMPLE] = uses[use]
    cuts = [cut(bank, *use) for _, use in order]
    with concurrent.futures.ThreadPoolExecutor() as pool:
        sounds = list(pool.map(lambda c: compress(c[0]), cuts))
    headers = {h for h, _ in sounds}
    assert len(headers) == 1
    identification, setup = headers.pop()

    data, sample_heads = b"", b""
    for (name, (number, *_)), (pcm, loop, loop_end), (_, sound) in zip(order, cuts, sounds):
        old = bank.samples[number]
        start = len(data)
        data += struct.pack("<I", len(pcm)) + b"".join(struct.pack("<H", len(p)) + p for p in sound)
        size[name] += len(data) - start
        sample_heads += struct.pack("<20sIIIIIBbHH", old.name.encode()[:19], start, len(data),
                                    loop, loop_end, old.rate, old.key, old.correction, 0, 0x11)
    sample_heads += struct.pack("<20sIIIIIBbHH", b"EOS", *[0] * 9)

    instrument_heads, all_zones = b"", []
    for name, zones in instrument_zones:
        instrument_heads += struct.pack("<20sH", name.encode()[:19], len(all_zones))
        all_zones += zones
    instrument_heads += struct.pack("<20sH", b"EOI", len(all_zones))
    pbag, pgen = bags(preset_zones)
    ibag, igen = bags(all_zones)
    info = (chunk(b"ifil", struct.pack("<HH", 2, 1)) + chunk(b"INAM", b"Hemulator GM\0")
            + chunk(b"ICOP", b"Copyright (c) 2000-2002, 2008 Frank Wen. MIT License\0"))
    # The modulators are the standard ones
    records = b"".join(chunk(*c) for c in [
        (b"phdr", preset_heads), (b"pbag", pbag), (b"pmod", bytes(10)), (b"pgen", pgen),
        (b"inst", instrument_heads), (b"ibag", ibag), (b"imod", bytes(10)), (b"igen", igen),
        (b"shdr", sample_heads)])
    body = (b"sfbk" + chunk(b"LIST", b"INFO" + info)
            + chunk(b"LIST", b"sdta" + chunk(b"vhdr", struct.pack("<I", len(identification)) + identification + setup)
                    + chunk(b"smpl", data))
            + chunk(b"LIST", b"pdta" + records))
    with open(target, "wb") as f:
        f.write(chunk(b"RIFF", body))
    print(f"{len(order)} samples, {sum(len(c[0]) for c in cuts) / 44100:.0f} s, "
          f"{len(data)} bytes of sound, {len(records)} of records, {len(setup)} of tables")
    for name, bytes_ in size.most_common(25):
        print(f"{bytes_:8} {name}")


main()
