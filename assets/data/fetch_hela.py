"""Reconstruct assets/data/oversize/hela_em.ome.zarr from the CellMap deposit.

Mirrors assets/data/hela_em.ome.zarr.LICENSE.txt: the two coarsest deposited
levels s2 and s3 are copied chunk for chunk and renamed to levels 0 and 1.
"""

import concurrent.futures
import hashlib
import json
import pathlib
import urllib.request

BASE = "https://janelia-cosem-datasets.s3.amazonaws.com/jrc_hela-2/jrc_hela-2.zarr/recon-1/em/fibsem-uint8"
DEST = pathlib.Path(__file__).parent / "oversize" / "hela_em.ome.zarr"

LEVELS = {"s2": "0", "s3": "1"}


def fetch(url: str) -> bytes:
    with urllib.request.urlopen(url, timeout=60) as response:
        return response.read()


def chunk_grid(shape: list[int], chunks: list[int]) -> list[str]:
    counts = [(s + c - 1) // c for s, c in zip(shape, chunks)]
    keys = []
    for z in range(counts[0]):
        for y in range(counts[1]):
            for x in range(counts[2]):
                keys.append(f"{z}/{y}/{x}")
    return keys


def main() -> None:
    arrays = {}
    for deposited in LEVELS:
        meta = json.loads(fetch(f"{BASE}/{deposited}/.zarray"))
        arrays[deposited] = meta

    tasks = []
    for deposited, meta in arrays.items():
        for key in chunk_grid(meta["shape"], meta["chunks"]):
            tasks.append((deposited, key))
    print(f"chunks: {len(tasks)}")

    DEST.mkdir(parents=True, exist_ok=True)
    (DEST / ".zgroup").write_bytes(fetch(f"{BASE}/.zgroup"))

    attrs = json.loads(fetch(f"{BASE}/.zattrs"))
    multiscales = attrs["multiscales"]
    for scale in multiscales:
        datasets = [d for d in scale["datasets"] if d["path"] in LEVELS]
        for dataset in datasets:
            dataset["path"] = LEVELS[dataset["path"]]
        scale["datasets"] = datasets
    (DEST / ".zattrs").write_text(json.dumps(attrs, indent=4))

    for deposited, renamed in LEVELS.items():
        level = DEST / renamed
        level.mkdir(parents=True, exist_ok=True)
        meta = arrays[deposited]
        (level / ".zarray").write_text(json.dumps(meta, indent=4))
        for key in chunk_grid(meta["shape"], meta["chunks"]):
            target = level / key
            target.parent.mkdir(parents=True, exist_ok=True)

    digest = hashlib.sha256()
    failures = []

    def download(task):
        deposited, key = task
        renamed = LEVELS[deposited]
        target = DEST / renamed / key
        if target.exists() and target.stat().st_size > 0:
            return (task, target.read_bytes(), None)
        try:
            data = fetch(f"{BASE}/{deposited}/{key}")
            target.write_bytes(data)
            return (task, data, None)
        except Exception as error:
            return (task, None, str(error))

    done = 0
    records = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=48) as pool:
        for task, data, error in pool.map(download, tasks):
            done += 1
            if error:
                failures.append((task, error))
            else:
                deposited, key = task
                rel = f"{LEVELS[deposited]}/{key}"
                records[rel] = hashlib.sha256(data).hexdigest()
            if done % 500 == 0:
                print(f"{done}/{len(tasks)} ({len(failures)} failures)")

    lines = []
    for rel in sorted(records):
        lines.append(f"{records[rel]}  {rel}")
    aggregate = hashlib.sha256("\n".join(lines).encode()).hexdigest()
    print(f"files: {len(records)}, aggregate sha256: {aggregate}")
    print(f"expected per license: bde32f93cc2ba8e6885b434d3a995fddffee977372478a392e485a31ab64bd99")
    if failures:
        print(f"FAILURES: {len(failures)}")
        for task, error in failures[:20]:
            print(task, error)


if __name__ == "__main__":
    main()
