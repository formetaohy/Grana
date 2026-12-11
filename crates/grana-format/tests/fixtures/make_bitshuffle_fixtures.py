import os
import struct

import bitshuffle.ext as ext
import h5py
import numpy as np

OUT = os.path.dirname(os.path.abspath(__file__))
os.makedirs(OUT, exist_ok=True)


def pattern(shape):
    z, y, x = shape
    arr = np.empty(shape, dtype="<u2")
    for zz in range(z):
        for yy in range(y):
            for xx in range(x):
                arr[zz, yy, xx] = 1000 + zz * 500 + (yy // 8) * 16 + (xx // 8) * 16 + (xx % 8)
    return arr


def chunk_coords(shape, chunks):
    coords = [range(0, s, c) for s, c in zip(shape, chunks)]

    def rec(index, acc):
        if index == len(coords):
            yield tuple(acc)
            return
        for value in coords[index]:
            yield from rec(index + 1, acc + [value])

    yield from rec(0, [])


def patch_message(path, cd_values):
    blob = bytearray(open(path, "rb").read())
    sig = b"shuffle\x00"
    patched = False
    start = 0
    while True:
        idx = blob.find(sig, start)
        if idx < 0:
            break
        fid, name_len, _flags, ncd = struct.unpack_from("<HHHH", blob, idx - 8)
        if fid == 2 and name_len == 8 and ncd == 1:
            struct.pack_into("<H", blob, idx - 8, 32008)
            struct.pack_into("<H", blob, idx - 2, len(cd_values))
            cd_at = idx + 8
            for j, value in enumerate(cd_values):
                struct.pack_into("<I", blob, cd_at + 4 * j, value)
            blob[idx - 15] = 1
            patched = True
            break
        start = idx + 8
    assert patched, "shuffle filter entry not found"
    open(path, "wb").write(bytes(blob))


def build(path, shape, chunks, kwargs, encode, cd_values):
    data = pattern(shape)
    with h5py.File(path, "w") as f:
        group = f.create_group("DataSet/ResolutionLevel 0/TimePoint 0/Channel 0")
        ds = group.create_dataset("Data", shape=shape, dtype="<u2", chunks=chunks, data=data, **kwargs)
        places = []
        for coord in chunk_coords(shape, chunks):
            info = ds.id.get_chunk_info_by_coord(coord)
            places.append((coord, info.byte_offset, info.size))
    encoded_lens = {}
    with open(path, "r+b") as raw:
        for coord, offset, size in places:
            slices = tuple(slice(c, c + k) for c, k in zip(coord, chunks))
            encoded = encode(np.ascontiguousarray(data[slices]))
            assert len(encoded) <= size, (len(encoded), size)
            encoded_lens[coord] = len(encoded)
            raw.seek(offset)
            raw.write(encoded + b"\x00" * (size - len(encoded)))
    patch_message(path, cd_values)
    # sanity: decode patched chunk bytes with the reference library
    blob = open(path, "rb").read()
    for coord, offset, size in places:
        slices = tuple(slice(c, c + k) for c, k in zip(coord, chunks))
        want = data[slices]
        if "lz4" in path:
            got = ext.decompress_lz4(
                np.frombuffer(
                    blob[offset + 12 : offset + encoded_lens[coord]], dtype=np.uint8
                ),
                want.shape,
                np.dtype("<u2"),
            )
        elif "odd" in path:
            got = ext.bitunshuffle(
                np.frombuffer(blob[offset : offset + size], dtype="<u2"), block_size=128
            )
        else:
            got = ext.bitunshuffle(np.frombuffer(blob[offset : offset + size], dtype="<u2"))
        got_arr = np.frombuffer(bytes(got)[: want.nbytes], dtype="<u2").reshape(want.shape)
        assert np.array_equal(got_arr, want), (path, coord)
    print("built", os.path.basename(path), flush=True)
    return path


plain_path = os.path.join(OUT, "bitshuffle-plain.ims")
build(
    plain_path,
    (1, 32, 32),
    (1, 32, 32),
    dict(shuffle=True),
    lambda arr: ext.bitshuffle(arr).tobytes(),
    [2],
)

odd_path = os.path.join(OUT, "bitshuffle-odd.ims")
build(
    odd_path,
    (1, 30, 30),
    (1, 15, 15),
    dict(shuffle=True, fletcher32=True),
    lambda arr: ext.bitshuffle(arr, block_size=128).tobytes(),
    [0, 0, 2, 128],
)

def encode_lz4(arr):
    framed = ext.compress_lz4(arr).tobytes()
    return struct.pack(">QI", arr.nbytes, 8192) + framed


lz4_path = os.path.join(OUT, "bitshuffle-lz4.ims")
build(
    lz4_path,
    (1, 32, 32),
    (1, 32, 32),
    dict(shuffle=True, fletcher32=True),
    encode_lz4,
    [0, 0, 2, 0, 2],
)
print("done")
