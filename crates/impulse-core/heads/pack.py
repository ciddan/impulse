#!/usr/bin/env python3
"""Choose nine heads that cover the HUTUBS collection, and pack them for Impulse.

    python3 pack.py FOLDER_WITH_SOFA_FILES

Needs numpy and h5dump. The files are pp1_HRIRs_measured.sofa to
pp96_HRIRs_measured.sofa from https://sofacoustics.org/data/database/hutubs/.
Prints the heads from the most typical one, and the three rounds, for heads.rs.
"""
import itertools
import subprocess
import sys
import tempfile
import wave
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

SOFA_RATE, RATE = 44100, 48000
LENGTH, FADE = 320, 32
# Degrees above ear level.
HEIGHTS = range(-30, 31, 10)
# The same heads as 1 and 22, measured again.
AGAIN = (96, 88)
# This much time between the ears matters as much as 1 dB.
US_PER_DB = 40


def load(folder):
    def values(tmp, n, name):
        out = Path(tmp) / f"{n}-{name}"
        sofa = folder / f"pp{n}_HRIRs_measured.sofa"
        cmd = ["h5dump", "-d", f"/{name}", "-b", "LE", "-o", str(out), str(sofa)]
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)
        return np.fromfile(out, "<f8")

    ids = [n for n in range(1, 97) if n not in AGAIN]
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(4) as pool:
        places = values(tmp, 1, "SourcePosition").reshape(-1, 3)
        irs = pool.map(lambda n: values(tmp, n, "Data.IR").reshape(len(places), 2, -1), ids)
        return ids, places, np.array(list(irs))


def evened_out(irs, weight):
    """Take away what an ear does to sound from everywhere at once. Headphones
    have that in their sound already, so it would count twice."""
    size = 4096
    f = np.fft.rfftfreq(size, 1 / SOFA_RATE)
    x = np.fft.rfft(irs, size)
    power = (np.abs(x) ** 2 * weight[None, :, None, None]).sum(1)
    smooth = np.empty_like(power)
    for k, hz in enumerate(f):
        near = (f >= hz * 2 ** (-1 / 12)) & (f <= hz * 2 ** (1 / 12))
        smooth[..., k] = power[..., near].mean(-1)
    # Too little sound to go by at the very ends.
    lo, hi = np.searchsorted(f, [200, 18000])
    smooth[..., :lo] = smooth[..., lo : lo + 1]
    smooth[..., hi:] = smooth[..., hi : hi + 1]
    # The filter that does it without delaying anything.
    cepstrum = np.fft.irfft(-0.5 * np.log(smooth))
    cepstrum[..., 1 : size // 2] *= 2
    cepstrum[..., size // 2 + 1 :] = 0
    return x * np.exp(np.fft.rfft(cepstrum))[:, None]


def distances(spectra, irs, azimuth, level):
    """How much heads differ in what gives away direction, at ear level."""
    f = np.fft.rfftfreq(4096, 1 / SOFA_RATE)
    power = np.abs(spectra[:, level]) ** 2
    centres = 700 * 2 ** (np.arange(18) / 4)
    bands = [(f >= c / 2**0.125) & (f < c * 2**0.125) for c in centres]
    db = np.stack([10 * np.log10(power[..., b].mean(-1)) for b in bands], -1)
    db = db.reshape(len(db), -1)
    side = [(irs[:, level][:, list(azimuth).index(a)]) for a in (270, 90)]
    ears = np.array([(delay_us(r) - delay_us(l)) / 2 for r, l in zip(*side)])
    d = np.sqrt(((db[:, None] - db[None]) ** 2).mean(-1))
    return np.hypot(d, (ears[:, None] - ears[None]) / US_PER_DB)


def delay_us(pair):
    f = np.fft.rfftfreq(2048, 1 / SOFA_RATE)
    a, b = np.fft.rfft(pair, 2048)
    cross = np.where(f > 1500, 0, a * b.conj())
    c = np.roll(np.fft.irfft(cross, 16384), 8192)
    return (c.argmax() - 8192) / (8 * SOFA_RATE) * 1e6


def nine(d):
    """The nine that leave everyone close to one of them."""
    rng = np.random.default_rng(1)
    best = None
    for _ in range(400):
        c = rng.choice(len(d), 9, replace=False)
        while True:
            groups = d[:, c].argmin(1)
            members = [np.flatnonzero(groups == j) for j in range(9)]
            new = np.array([m[d[np.ix_(m, m)].sum(0).argmin()] for m in members])
            if (new == c).all():
                break
            c = new
        cost = d[:, c].min(1).mean()
        if best is None or cost < best[0]:
            best = (cost, c)
    typical = d.sum(0)
    return sorted(best[1], key=lambda i: typical[i])


def rounds(d):
    """Three times three, as easy to tell apart as possible."""
    least = lambda t: min(d[a, b] for a, b in itertools.combinations(t, 2))
    every = []
    for a in itertools.combinations(range(1, 9), 2):
        rest = [i for i in range(1, 9) if i not in a]
        for b in itertools.combinations(rest[1:], 2):
            last = tuple(i for i in rest[1:] if i not in b)
            every.append(((0, *a), (rest[0], *b), last))
    return max(every, key=lambda r: min(map(least, r)))


def ring(places, height):
    """The 36 directions at a height, from the front around by the left."""
    at = np.flatnonzero(np.abs(places[:, 1] - height) < 1)
    at = at[places[at, 0].argsort()]
    assert list(places[at, 0].round()) == list(range(0, 360, 10))
    return at


def pack(file, spectra):
    """`spectra` has a row for every height."""
    size = round(4096 * RATE / SOFA_RATE / 2) * 2
    x = np.zeros((*spectra.shape[:-1], size // 2 + 1), complex)
    x[..., : spectra.shape[-1]] = spectra[..., : size // 2 + 1]
    # Counts the slight rounding of `size`: 0.01 %, far too little to hear.
    y = np.fft.irfft(x, size)[..., :LENGTH].reshape(len(x), -1, LENGTH)
    y[..., -FADE:] *= 0.5 + 0.5 * np.cos(np.pi * np.arange(FADE) / FADE)
    y = np.round(y / np.abs(y).max() * 32000).astype("<i2")
    with wave.open(str(file), "wb") as w:
        w.setparams((y.shape[1], 2, RATE, len(y) * LENGTH, "NONE", None))
        w.writeframes(y.transpose(0, 2, 1).tobytes())


def main():
    ids, places, irs = load(Path(sys.argv[1]))
    weight = np.cos(np.radians(places[:, 1])) + 0.02
    spectra = evened_out(irs, weight / weight.sum())
    level = ring(places, 0)
    d = distances(spectra, irs, range(0, 360, 10), level)
    chosen = nine(d)
    rings = np.array([ring(places, h) for h in HEIGHTS])
    for i in chosen:
        pack(Path(__file__).parent / f"pp{ids[i]}.wav", spectra[i][rings])
    among = d[np.ix_(chosen, chosen)]
    print("heads, most typical first:", [ids[i] for i in chosen])
    print("rounds:", rounds(among))
    print("everyone's distance to the closest: %.2f" % d[:, chosen].min(1).mean())
    print("closest two of the nine: %.2f" % among[np.triu_indices(9, 1)].min())


if __name__ == "__main__":
    main()
