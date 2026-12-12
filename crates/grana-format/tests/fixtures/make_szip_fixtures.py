import os

import imagecodecs
import numpy as np

OUT = os.path.dirname(os.path.abspath(__file__))

NN = 32
MSB = 16
LSB = 8


def gradient(count, high):
    return np.array([(index * 3 + index // 7) % high for index in range(count)])


def mixed(count, high):
    rng = np.random.default_rng(20261212)
    values = np.zeros(count, dtype=np.uint64)
    third = count // 3
    for index in range(third):
        values[index] = (index * 2 + index // 5) % high
    noise = rng.integers(0, high, size=third, dtype=np.uint64)
    values[third : 2 * third] = noise
    return values


def noise(count, high):
    rng = np.random.default_rng(7919)
    return rng.integers(0, high, size=count, dtype=np.uint64)


def zeros(count, _high):
    return np.zeros(count, dtype=np.uint64)


def constant(count, _high):
    return np.full(count, 42, dtype=np.uint64)


def jitter(count, high):
    rng = np.random.default_rng(424242)
    base = np.array([(index * 3) % high for index in range(count)], dtype=np.uint64)
    spread = rng.integers(0, 25, size=count, dtype=np.uint64)
    return (base + spread) % high


def sawtooth(count, high):
    base = np.array([(index // 2 * 5) % (high // 2) for index in range(count)], dtype=np.uint64)
    parity = np.array([index % 2 for index in range(count)], dtype=np.uint64)
    return (base + parity) % high


def emit(name, bits, mask, ppb, pps, count, pattern):
    high = 1 << min(bits, 32)
    values = pattern(count, high) % high
    order = ">" if mask & MSB else "<"
    width = {8: "u1", 16: "u2", 32: "u4", 64: "u8"}[bits]
    array = values.astype(order + width)
    raw = array.tobytes()
    encoded = bytes(imagecodecs.szip_encode(raw, mask, ppb, bits, pps))
    decoded = bytes(imagecodecs.szip_decode(encoded, mask, ppb, bits, pps, out=len(raw)))
    assert decoded == raw, name
    stem = f"szipvec-{bits}-{mask}-{ppb}-{pps}-{name}"
    with open(os.path.join(OUT, stem + ".raw"), "wb") as target:
        target.write(raw)
    chunk = len(raw).to_bytes(4, "little") + encoded
    with open(os.path.join(OUT, stem + ".bin"), "wb") as target:
        target.write(chunk)
    print("built", stem, len(raw), "->", len(chunk), flush=True)


emit("mixed", 8, NN | LSB, 8, 10, 96, mixed)
emit("gradient", 8, NN | MSB, 16, 64, 256, gradient)
emit("mixed", 8, LSB, 16, 64, 256, mixed)
emit("mixed", 16, NN | MSB, 8, 10, 96, mixed)
emit("gradient", 16, NN | LSB, 16, 64, 256, gradient)
emit("mixed", 16, MSB, 16, 64, 256, mixed)
emit("mixed", 32, NN | MSB, 8, 11, 96, mixed)
emit("gradient", 32, NN | LSB, 16, 64, 128, gradient)
emit("mixed", 64, NN | MSB, 8, 16, 64, mixed)
emit("zeros", 8, NN | LSB, 8, 10, 96, zeros)
emit("constant", 16, NN | MSB, 16, 64, 256, constant)
emit("noise", 8, LSB, 16, 64, 256, noise)
emit("noise", 16, NN | LSB, 8, 32, 200, noise)
emit("zeros", 8, NN | LSB, 8, 64, 512, zeros)
emit("zeros", 8, NN | LSB, 8, 512, 4096, zeros)
emit("jitter", 16, NN | MSB, 16, 64, 256, jitter)
emit("sawtooth", 8, NN | LSB, 8, 32, 128, sawtooth)
emit("jitter", 32, NN | MSB, 8, 16, 128, jitter)
print("done")
