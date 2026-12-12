import os
import struct

import bitshuffle.ext as ext
import h5py
import numpy as np
import zstandard as zstd_lib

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


def patch_message(path, cd_values, filter_id=32008, filter_name=None):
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
            struct.pack_into("<H", blob, idx - 8, filter_id)
            if filter_name is not None:
                blob[idx:idx + 8] = filter_name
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


def build(path, shape, chunks, kwargs, encode, cd_values, filter_id=32008, filter_name=None):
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
    patch_message(path, cd_values, filter_id=filter_id, filter_name=filter_name)
    # sanity: decode patched chunk bytes with the reference library
    blob = open(path, "rb").read()
    for coord, offset, size in places:
        slices = tuple(slice(c, c + k) for c, k in zip(coord, chunks))
        want = data[slices]
        if "zstd-filter" in path:
            got_bytes = zstd_lib.ZstdDecompressor().decompress(
                blob[offset : offset + encoded_lens[coord]], max_output_size=want.nbytes
            )
        elif "bitshuffle-zstd" in path:
            raw = decode_zstd_blocked(
                blob[offset : offset + encoded_lens[coord]], want.nbytes, 2, 128
            )
            got_bytes = bytes(
                ext.bitunshuffle(np.frombuffer(raw, dtype="<u2"), block_size=128)
            )[: want.nbytes]
        elif "lz4" in path:
            got = ext.decompress_lz4(
                np.frombuffer(
                    blob[offset + 12 : offset + encoded_lens[coord]], dtype=np.uint8
                ),
                want.shape,
                np.dtype("<u2"),
                block_size=128 if "odd" in path else 0,
            )
            got_bytes = bytes(got)[: want.nbytes]
        elif "odd" in path:
            got = ext.bitunshuffle(
                np.frombuffer(blob[offset : offset + size], dtype="<u2"), block_size=128
            )
            got_bytes = bytes(got)[: want.nbytes]
        else:
            got = ext.bitunshuffle(np.frombuffer(blob[offset : offset + size], dtype="<u2"))
            got_bytes = bytes(got)[: want.nbytes]
        assert got_bytes == want.tobytes(), (path, coord)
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

def encode_lz4(arr, block_size=0):
    framed = ext.compress_lz4(arr, block_size=block_size).tobytes()
    block_bytes = (block_size or 4096) * arr.dtype.itemsize
    return struct.pack(">QI", arr.nbytes, block_bytes) + framed


def blocked_segments(n_elems, block_elems):
    segs = []
    left = n_elems
    while left >= block_elems:
        segs.append(block_elems)
        left -= block_elems
    partial = left - left % 8
    if partial:
        segs.append(partial)
        left -= partial
    return segs, left


def encode_zstd(arr, block_size):
    elem_size = arr.dtype.itemsize
    raw = ext.bitshuffle(arr, block_size=block_size).tobytes()
    out = bytearray(struct.pack(">QI", arr.nbytes, block_size * elem_size))
    pos = 0
    segs, tail = blocked_segments(arr.size, block_size)
    for n in segs:
        frame = zstd_lib.ZstdCompressor(level=3).compress(raw[pos : pos + n * elem_size])
        out += struct.pack(">I", len(frame)) + frame
        pos += n * elem_size
    out += raw[pos : pos + tail * elem_size]
    return bytes(out)


def decode_zstd_blocked(blob, nbytes, elem_size, block_elems):
    at = 12
    out = bytearray()
    left = nbytes // elem_size
    segs, tail = blocked_segments(left, block_elems)
    for n in segs:
        packed = struct.unpack_from(">I", blob, at)[0]
        at += 4
        out += zstd_lib.ZstdDecompressor().decompress(
            blob[at : at + packed], max_output_size=n * elem_size
        )
        at += packed
    out += blob[at : at + tail * elem_size]
    return bytes(out)


lz4_path = os.path.join(OUT, "bitshuffle-lz4.ims")
build(
    lz4_path,
    (1, 32, 32),
    (1, 32, 32),
    dict(shuffle=True, fletcher32=True),
    encode_lz4,
    [0, 0, 2, 0, 2],
)

lz4odd_path = os.path.join(OUT, "bitshuffle-lz4odd.ims")
build(
    lz4odd_path,
    (1, 33, 33),
    (1, 33, 33),
    dict(shuffle=True, fletcher32=True),
    lambda arr: encode_lz4(arr, 128),
    [0, 0, 2, 128, 2],
)

zstd_path = os.path.join(OUT, "bitshuffle-zstd.ims")
build(
    zstd_path,
    (1, 33, 33),
    (1, 33, 33),
    dict(shuffle=True, fletcher32=True),
    lambda arr: encode_zstd(arr, 128),
    [0, 0, 2, 128, 3, 3],
)

zstd_filter_path = os.path.join(OUT, "zstd-filter.ims")
build(
    zstd_filter_path,
    (1, 32, 32),
    (1, 32, 32),
    dict(shuffle=True, fletcher32=True),
    lambda arr: zstd_lib.ZstdCompressor(level=3).compress(np.ascontiguousarray(arr).tobytes()),
    [3],
    filter_id=32015,
    filter_name=b"zstd\x00\x00\x00\x00",
)
print("done")
