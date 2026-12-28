#!/usr/bin/env bash
# A successor dry run migrates a disposable copy, never the live home.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1
work=$(mktemp -d "$root/.dev/server-dry-run-XXXXXX") || exit 1
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

server="$bin/gongga-server"; [[ -x "$server" ]] || server="$bin/gongga-server.exe"
home="$work/source"
copy="$work/copy"
log="$work/dry-run.log"
mkdir -p "$home"
git clone -q --shared "${GONGGA_SHIP_URL:-$root/ship}" "$home/ship"
printf '22\n' > "$home/version"
printf '999999\n' > "$home/server.lock"
printf '127.0.0.1:1\n' > "$home/server.http"
cat > "$work/providers.toml" <<'TOML'
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  modalities = ["text"]

  [provider.model.price]
  currency = "USD"
  unit = "per_1m_tokens"
  input = 0
  output = 0
  cache_read = 0
TOML

uv run --no-project python - "$home/gongga.db" "$copy" <<'PY'
import json
import shutil
import sqlite3
import sys
from pathlib import Path

database, destination = sys.argv[1:]
conn = sqlite3.connect(database)
conn.execute("pragma journal_mode=wal")
conn.execute("create table messages (id integer primary key, display text not null)")
conn.execute("create table pending_tasks (id integer primary key, payload text not null)")
conn.execute("create table channels (id integer primary key)")
conn.execute("""
create trigger context_no_update before update on messages
begin
    select raise(abort, 'context is append only: no API may change a written row');
end
""")
old = {"role": "user", "text": "look", "images": [
    {"path": "shot.png", "media_type": "image/png", "copy": 7}
]}
conn.execute("insert into messages values (1, ?)", (json.dumps(old),))
conn.execute("insert into pending_tasks values (1, ?)", (json.dumps(old),))
conn.commit()
# The same snapshot an evolve swap takes: SQLite's backup API on the live WAL,
# then the tree without the runtime claim files (evolve/snapshot.rs in Rust).
source = Path(database).parent
dest = Path(destination)
dest.mkdir(parents=True)
reader = sqlite3.connect(f"file:{Path(database).as_posix()}?mode=ro", uri=True)
writer = sqlite3.connect(dest / "gongga.db")
reader.backup(writer)
writer.close()
reader.close()
runtime = {"gongga.db", "gongga.db-wal", "gongga.db-shm", "server.lock", "server.http"}
shutil.copytree(source, dest, dirs_exist_ok=True, symlinks=True,
                ignore=lambda _directory, names: runtime.intersection(names))
conn.close()
PY
for attempt in 1 2; do
  env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
    GONGGA_PROVIDERS_CATALOG="$work/providers.toml" GONGGA_PROVIDER=fake GONGGA_MODEL=flash \
    GONGGA_API_KEY=fake GONGGA_KEY=fake "$server" --home "$copy" --dry-run >>"$log" 2>&1 || {
      cat "$log" >&2
      exit 1
    }
done

grep -q '^dry run ok' "$log"
[[ "$(cat "$copy/version")" == 24 ]]
[[ ! -e "$copy/server.lock" && ! -e "$copy/server.http" ]]
[[ "$(cat "$home/version")" == 22 ]]
uv run --no-project python - "$home/gongga.db" "$copy/gongga.db" <<'PY'
import json
import sqlite3
import sys

source, copy = sys.argv[1:]
for database, expected in ((source, "images"), (copy, "attachments")):
    conn = sqlite3.connect(database)
    row = json.loads(conn.execute("select display from messages where id=1").fetchone()[0])
    if expected == "attachments":
        assert expected in row and "images" not in row, row
    else:
        assert expected in row, row
    trigger = conn.execute(
        "select sql from sqlite_master where type='trigger' and name='context_no_update'"
    ).fetchone()
    assert trigger, database
    if database == copy:
        try:
            conn.execute("update messages set display=display where id=1")
        except sqlite3.IntegrityError as error:
            assert "append only" in str(error), error
        else:
            raise AssertionError("append-only trigger was not restored")
    conn.close()
PY

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
printf 'PASS · server-dry-run · %s\n' "$sha"
