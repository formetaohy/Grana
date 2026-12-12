import hashlib
import os

import imagecodecs
import numpy as np

OUT = os.path.dirname(os.path.abspath(__file__))


def emit(name, data):
    path = os.path.join(OUT, name)
    with open(path, "wb") as f:
        f.write(data)
    print(name, len(data), hashlib.sha256(data).hexdigest())


def xz_gray16():
    values = (1000 + np.arange(24) * 257).astype("<u2")
    raw = values.tobytes()
    encoded = imagecodecs.lzma_encode(raw)
    assert imagecodecs.lzma_decode(encoded) == raw
    emit("tiff-xz-gray16.bin", encoded)
    emit("tiff-xz-gray16.raw", raw)


def lerc_gray16():
    values = (1000 + np.arange(24) * 257).astype("<u2").reshape(4, 6)
    encoded = imagecodecs.lerc_encode(values)
    assert np.array_equal(imagecodecs.lerc_decode(encoded), values)
    emit("tiff-lerc-gray16.bin", encoded)
    emit("tiff-lerc-gray16.raw", values.tobytes())


def lerc_rgb16():
    index = np.arange(72).reshape(4, 6, 3)
    values = (index * 13 + np.array([0, 500, 2000])).astype("<u2")
    encoded = imagecodecs.lerc_encode(values)
    assert np.array_equal(imagecodecs.lerc_decode(encoded), values)
    emit("tiff-lerc-rgb16.bin", encoded)
    emit("tiff-lerc-rgb16.raw", values.tobytes())


xz_gray16()
lerc_gray16()
lerc_rgb16()
print("done")
