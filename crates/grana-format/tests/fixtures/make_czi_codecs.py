import hashlib
import io
import os

import imagecodecs
import numpy as np
from PIL import Image

OUT = os.path.dirname(os.path.abspath(__file__))


def emit(name, data):
    path = os.path.join(OUT, name)
    with open(path, "wb") as f:
        f.write(data)
    print(name, len(data), hashlib.sha256(data).hexdigest())


def gray_jpeg():
    values = ((np.arange(24) * 37 + 11) % 256).astype(np.uint8).reshape(4, 6)
    buf = io.BytesIO()
    Image.fromarray(values, mode="L").save(buf, format="JPEG", quality=95, subsampling=0)
    encoded = buf.getvalue()
    decoded = np.array(Image.open(io.BytesIO(encoded)))
    assert decoded.shape == values.shape
    emit("czi-jpeg-gray.jpg", encoded)
    emit("czi-jpeg-gray.raw", decoded.tobytes())


def rgb_jpeg():
    index = np.arange(24)
    rgb = np.empty((4, 6, 3), dtype=np.uint8)
    rgb[..., 0] = (200 + index % 3).astype(np.uint8).reshape(4, 6)
    rgb[..., 1] = ((index * 13) % 256).astype(np.uint8).reshape(4, 6)
    rgb[..., 2] = (100 - index * 7).astype(np.uint8).reshape(4, 6)
    buf = io.BytesIO()
    Image.fromarray(rgb, mode="RGB").save(buf, format="JPEG", quality=95, subsampling=0)
    encoded = buf.getvalue()
    decoded = np.array(Image.open(io.BytesIO(encoded)))
    assert decoded.shape == rgb.shape
    emit("czi-jpeg-rgb.jpg", encoded)
    emit("czi-jpeg-rgb.raw", decoded.tobytes())
    # the R and B planes must stay distinguishable for the channel-order test
    assert not np.array_equal(decoded[..., 0], decoded[..., 2])


def lzw_gray16():
    values = (1000 + np.arange(24) * 257).astype("<u2")
    raw = values.tobytes()
    encoded = imagecodecs.lzw_encode(raw)
    assert imagecodecs.lzw_decode(encoded) == raw
    emit("czi-lzw-gray16.bin", encoded)
    emit("czi-lzw-gray16.raw", raw)


def lzw_bgr24():
    raw = bytearray()
    for index in range(6):
        raw += bytes([10 + index, 100 + index, 200 + index])
    encoded = imagecodecs.lzw_encode(bytes(raw))
    assert imagecodecs.lzw_decode(encoded) == bytes(raw)
    emit("czi-lzw-bgr24.bin", encoded)
    emit("czi-lzw-bgr24.raw", bytes(raw))


def chunked(name, raw, codec, chunksize, itemsize=1, hilo=False):
    encoded = imagecodecs.chunked_encode(
        raw, codec=codec, chunksize=chunksize, itemsize=itemsize, hilo=hilo
    )
    assert imagecodecs.chunked_decode(encoded, itemsize=itemsize) == raw
    emit(f"czi-chunked-{name}.bin", encoded)
    emit(f"czi-chunked-{name}.raw", raw)


def chunked_codecs():
    values = (1000 + np.arange(24) * 257).astype("<u2")
    raw = values.tobytes()
    chunked("zstd-gray16", raw, "zstd", 16, itemsize=2)
    chunked("lz4-gray16", raw, "lz4", 16, itemsize=2)
    chunked("hilo-gray16", raw, "zstd", 16, itemsize=2, hilo=True)


gray_jpeg()
rgb_jpeg()
lzw_gray16()
lzw_bgr24()
chunked_codecs()
print("done")
