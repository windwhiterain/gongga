#!/usr/bin/env python3
"""Copy a live home for a successor dry run.

The database is snapshotted with SQLite's backup API so a live WAL cannot make
the copy inconsistent. Runtime lock/address files are not part of the snapshot.
"""

import argparse
import shutil
import sqlite3
from pathlib import Path


RUNTIME_FILES = {"gongga.db", "gongga.db-wal", "gongga.db-shm", "server.lock", "server.http"}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("source")
    parser.add_argument("destination")
    args = parser.parse_args()
    source = Path(args.source).resolve()
    destination = Path(args.destination).resolve()
    if not source.is_dir():
        raise SystemExit(f"copy_home: source is not a directory: {source}")
    if destination.exists():
        raise SystemExit(f"copy_home: destination already exists: {destination}")
    destination.mkdir(parents=True)

    database = source / "gongga.db"
    if database.is_file():
        reader = sqlite3.connect(f"file:{database.as_posix()}?mode=ro", uri=True)
        writer = sqlite3.connect(destination / "gongga.db")
        try:
            reader.backup(writer)
        finally:
            writer.close()
            reader.close()

    shutil.copytree(
        source,
        destination,
        dirs_exist_ok=True,
        symlinks=True,
        ignore=lambda _directory, names: RUNTIME_FILES.intersection(names),
    )
    print(destination)


if __name__ == "__main__":
    main()
