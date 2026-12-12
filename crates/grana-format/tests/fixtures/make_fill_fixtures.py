import os

import h5py
import numpy as np

OUT = os.path.dirname(os.path.abspath(__file__))
os.makedirs(OUT, exist_ok=True)


def build(path, dtype, fill_value, big_endian):
    shape = (1, 64, 64)
    chunks = (1, 32, 32)
    with h5py.File(path, "w") as f:
        group = f.create_group("DataSet/ResolutionLevel 0/TimePoint 0/Channel 0")
        dataset = group.create_dataset(
            "Data",
            shape=shape,
            dtype=np.dtype(dtype),
            chunks=chunks,
            fillvalue=fill_value,
        )
        first = np.zeros((32, 32), dtype=">u2" if big_endian else "<u2")
        for y in range(32):
            for x in range(32):
                first[y, x] = 100 + y + x
        dataset[0, 0:32, 0:32] = first
        last = np.full((32, 32), 777, dtype=">u2" if big_endian else "<u2")
        dataset[0, 32:64, 32:64] = last
    occupied = []
    with h5py.File(path, "r") as f:
        dataset = f["DataSet/ResolutionLevel 0/TimePoint 0/Channel 0/Data"]
        for z in range(0, shape[0], chunks[0]):
            for y in range(0, shape[1], chunks[1]):
                for x in range(0, shape[2], chunks[2]):
                    info = dataset.id.get_chunk_info_by_coord((z, y, x))
                    if info.byte_offset is not None:
                        occupied.append((z, y, x))
    assert (0, 32, 0) not in occupied and (0, 0, 32) not in occupied, occupied
    assert (0, 0, 0) in occupied and (0, 32, 32) in occupied, occupied
    print("built", os.path.basename(path), flush=True)


build(os.path.join(OUT, "sparse-fill.ims"), "<u2", 4242, False)
build(os.path.join(OUT, "sparse-fill-be.ims"), ">u2", 4242, True)
build(os.path.join(OUT, "sparse-nofill.ims"), "<u2", None, False)
print("done")
