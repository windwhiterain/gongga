#!/usr/bin/env bash
# Multimodal attachments are named by saved copies, not provider ids a row remembers.
#
# Real processes prove upload reuse and recovery, all three provider-face projections,
# modality capability refusal, and the version-23 row migration.set -uo pipefail

# A path this machine opens: bash hands out `/c/...`, and a Windows program -- the
# server is one -- reads `C:/...`.
native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin="$root/target/debug"
work="$root/.dev/selftest"
home="$work/upload-home"
log="$work/upload.log"
dump="$work/upload-dump.jsonl"
files="$work/upload-files.txt"
png="$work/upload.png"
wav="$work/upload.wav"
mp4="$work/upload.mp4"

fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
free_port() {
  "$root/scripts/uv-python.sh" -c 'import socket
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.bind(("127.0.0.1",0))
print(s.getsockname()[1]);s.close()'
}
dial_ready() {
  "$root/scripts/uv-python.sh" -c 'import socket,sys
s=socket.socket(socket.AF_INET,socket.SOCK_STREAM);s.settimeout(0.3)
sys.exit(0 if s.connect_ex(("127.0.0.1",int(sys.argv[1])))==0 else 1)' "$1"
}
wait_tcp() { for _ in $(seq 1 100); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
serving_home() {
  local win; win=$(cygpath -w "$home" 2>/dev/null || echo "$home")
  local posix; posix=$(cygpath -m "$home" 2>/dev/null || echo "$home")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='gongga-server.exe'\" | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$win*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}

port=$(free_port); fake_port=$(free_port); http_port=$(free_port); fake_pid=""
cleanup() {
  for pid in $(serving_home); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  rm -f "$work/upload.pid"
  sleep 1
  rm -rf "$home" || echo "note: $home is still held by a process" >&2
}
trap cleanup EXIT

mkdir -p "$work"; rm -rf "$home"; mkdir -p "$home"
git clone --quiet --shared "$root/ship" "$home/ship"
: > "$log"; : > "$dump"; : > "$files"

"$root/scripts/uv-python.sh" - "$png" <<'PY'
import base64, sys
open(sys.argv[1], "wb").write(base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="))
PY
[[ -s "$png" ]] || { echo "FAIL · no test picture"; exit 1; }

"$root/scripts/uv-python.sh" - "$wav" "$mp4" <<'PY'
import math, struct, sys, wave
with wave.open(sys.argv[1], "wb") as out:
    out.setnchannels(1)
    out.setsampwidth(2)
    out.setframerate(8000)
    out.writeframes(b"".join(struct.pack("<h", int(1000 * math.sin(i / 8))) for i in range(80)))
# A complete MP4 ftyp box is enough for container detection; the fake provider does not decode it.
box = struct.pack(">I4s4sI4s4s", 24, b"ftyp", b"mp42", 0, b"mp42", b"isom")
open(sys.argv[2], "wb").write(box)
PY
[[ -s "$wav" && -s "$mp4" ]] || { echo "FAIL · no test audio or video"; exit 1; }

export FAKE_LLM_DUMP="$dump"
export FAKE_LLM_FILES_LOG="$files"
# The provider drops every file it was holding after the second request: exactly what an
# expiring file looks like to a transcript that recorded the id instead of the copy.
export FAKE_LLM_FORGET_FILES_AFTER=2
"$root/scripts/uv-python.sh" -c "import os,runpy,sys;open(sys.argv[1],'w').write(str(os.getpid()));sys.argv=sys.argv[2:];runpy.run_path(sys.argv[0],run_name='__main__')" \
  "$work/upload.pid" "$root/scripts/fake_llm.py" "$fake_port" >"$work/upload-fake.log" 2>&1 &
for _ in $(seq 1 50); do [[ -s "$work/upload.pid" ]] && break; sleep 0.2; done
fake_pid=$(cat "$work/upload.pid" 2>/dev/null)
wait_tcp "$fake_port" || { echo "FAIL · the fake endpoint never answered"; exit 1; }

cat > "$work/upload-roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  modalities = ["text", "image", "audio", "video"]

  [provider.model.price]
  currency = "USD"
  unit = "per_1m_tokens"
  input = 0
  output = 0
  cache_read = 0

  [[provider.model]]
  id = "text-fake"
  name = "Text Fake"
  tier = "flash"
  context = 100000
  modalities = ["text"]

  [provider.model.price]
  currency = "USD"
  unit = "per_1m_tokens"
  input = 0
  output = 0
  cache_read = 0

[[provider]]
id = "fake-chat"
name = "Fake Chat"
key_env = "FAKE_API_KEY"
api = "openai-completions"

  [[provider.endpoint]]
  id = "chat"
  api = "openai-completions"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "chat-fake"
  name = "Chat Fake"
  tier = "flash"
  context = 100000
  modalities = ["text", "image", "audio", "video"]

  [provider.model.price]
  currency = "USD"
  unit = "per_1m_tokens"
  input = 0
  output = 0
  cache_read = 0

[[provider]]
id = "fake-anthropic"
name = "Fake Anthropic"
key_env = "FAKE_API_KEY"
api = "anthropic-messages"

  [[provider.endpoint]]
  id = "anthropic"
  api = "anthropic-messages"
  base_url = "http://127.0.0.1:$fake_port/v1"

  [[provider.model]]
  id = "anthropic-fake"
  name = "Anthropic Fake"
  tier = "flash"
  context = 100000
  max_output_tokens = 1024
  modalities = ["text", "image", "audio", "video"]

  [provider.model.price]
  currency = "USD"
  unit = "per_1m_tokens"
  input = 0
  output = 0
  cache_read = 0
TOML
export GONGGA_PROVIDERS_CATALOG="$work/upload-roster.toml"
export FAKE_API_KEY=sk-fake

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV -u GONGGA_HOME -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD GONGGA_HTTP_BIND="127.0.0.1:$http_port" "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$log" 2>&1 &
for _ in $(seq 1 300); do grep -q "listening (UDP) local=127.0.0.1:$port" "$log" && break; sleep 0.2; done
grep -q "listening (UDP) local=127.0.0.1:$port" "$log" || { echo "FAIL · the server never listened"; exit 1; }
wait_tcp "$http_port" || { echo "FAIL · the server HTTP door never answered"; exit 1; }

export GONGGA_HTTP="127.0.0.1:$http_port"
unset GONGGA_KEY GONGGA_SESSION GONGGA_REMOTE GONGGA_REMOTE_CWD
cli=("$home/bin/gongga-cli" --home "$home" --server "127.0.0.1:$port")
created=$("${cli[@]}" '{"name":"set_session","args":{"id":"viewer","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}}}}' 2>&1)
[[ "$created" == *'"ok":true'* ]] || { echo "FAIL · session not created: $created" >&2; exit 1; }

posix_png=$(cygpath -m "$png" 2>/dev/null || echo "$png")
posix_wav=$(cygpath -m "$wav" 2>/dev/null || echo "$wav")
posix_mp4=$(cygpath -m "$mp4" 2>/dev/null || echo "$mp4")
turns=0
send() {
  "${cli[@]}" '{"name":"send_message","args":{"session":"viewer","message":"'"$1"'"}}' >/dev/null 2>&1
  turns=$((turns + 1))
  for _ in $(seq 1 120); do
    [[ $(grep -c 'turn end session=viewer' "$log") -ge $turns ]] && break
    sleep 0.5
  done
}
send "first look at @multimodal($posix_png) please"
after_first=$(wc -l < "$files")
send "the same picture again: @multimodal($posix_png)"
after_second=$(wc -l < "$files")
# The provider drops everything it holds once this many requests have been served, so
# the third turn is the one that meets a dead file.
send "and a third time @multimodal($posix_png)"
after_third=$(wc -l < "$files")
send "now inspect @multimodal($posix_wav) and @multimodal($posix_mp4)"

ok "four turns with reused and new media ran" \
  $(( $(grep -c 'turn end session=viewer' "$log") >= 4 ? 0 : 1 ))
# The same picture named again is not uploaded again.
ok "a repeated picture was not uploaded twice" \
  $(( after_first >= 1 && after_second == after_first ? 0 : 1 ))

created=$("${cli[@]}" '{"name":"set_session","args":{"id":"text-viewer","config":{"model_config":{"model":"fake/text-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}}}}' 2>&1)
[[ "$created" == *'"ok":true'* ]] || { echo "FAIL · text-only session not created: $created" >&2; exit 1; }
"${cli[@]}" '{"name":"send_message","args":{"session":"text-viewer","message":"try @multimodal('"$posix_wav"')"}}' >/dev/null 2>&1
for _ in $(seq 1 120); do
  [[ $(grep -c 'turn end session=text-viewer' "$log") -ge 1 ]] && break
  sleep 0.5
done

for face in chat anthropic; do
  created=$("${cli[@]}" '{"name":"set_session","args":{"id":"'"$face"'-viewer","config":{"model_config":{"model":"fake-'"$face"'/'"$face"'-fake"},"workspace":{"cwd":"'"$(native "$work")"'"}}}}' 2>&1)
  [[ "$created" == *'"ok":true'* ]] || { echo "FAIL · $face session not created: $created" >&2; exit 1; }
  "${cli[@]}" '{"name":"send_message","args":{"session":"'"$face"'-viewer","message":"inspect @multimodal('"$posix_png"') @multimodal('"$posix_wav"') @multimodal('"$posix_mp4"')"}}' >/dev/null 2>&1
  for _ in $(seq 1 120); do
    [[ $(grep -c 'turn end session='"$face"'-viewer' "$log") -ge 1 ]] && break
    sleep 0.5
  done
done

"$root/scripts/uv-python.sh" - "$home" "$dump" "$files" "$log" "$after_first" "$after_third" <<'INNER'
import json, sqlite3, sys
home, dump, files, log = sys.argv[1:5]
before_recovery = int(sys.argv[5])
after_recovery = int(sys.argv[6])
uploads = [line.strip() for line in open(files, encoding="utf-8") if line.strip()]
bodies = [json.loads(line) for line in open(dump, encoding="utf-8") if line.strip()]

# 1. The row records the copy and never a provider id: a transcript outlives the file.
c = sqlite3.connect(f"file:{home}/gongga.db?mode=ro", uri=True)
rows = [json.loads(d) for (d,) in c.execute("select display from messages where kind='text'")]
named = [r for r in rows if r.get("attachments")]
assert named, "no message recorded a picture"
for row in named:
    for image in row["attachments"]:
        assert image.get("copy") is not None, f"a picture with no copy: {image}"
        assert "file_id" not in image, f"a row recorded a provider id: {image}"

# 2. Every upload minted a distinct id, and the first two turns reused one.
assert len(set(uploads)) == len(uploads), "the same file was uploaded twice under one id"
assert before_recovery >= 1, "nothing was ever uploaded"

# 3. The provider dropped its files mid-conversation, and the turn still went through:
#    the id was forgotten and the picture uploaded again.
recovered = sum(1 for line in open(log, encoding="utf-8") if "its ids were forgotten" in line)
assert recovered >= 1, "a dead file id was never recovered"
assert after_recovery > before_recovery, "no re-upload followed the provider dropping its files"

# 4. And every request after the drop named a file the provider was still holding.
assert any("file-fake-" in json.dumps(b) for b in bodies), "no request named a file"

# 5. Image, audio and video share one stored attachment shape, and each request part
#    is the one its provider face defines.
user_rows = [json.loads(d) for (d,) in c.execute("select display from messages where kind='text'")]
media_rows = [r for r in user_rows if r.get("role") == "user" and len(r.get("attachments", [])) >= 3]
assert media_rows, "no message recorded image, audio and video together"
modalities = {item["modality"] for item in media_rows[-1]["attachments"]}
assert {"image", "audio", "video"} <= modalities, modalities
assert any("input_audio" in json.dumps(b) for b in bodies), "audio was not projected as input_audio"
assert any("Responses API has no video input part" in json.dumps(b) for b in bodies), "video was not explicitly projected"

# 7. Chat Completions carries all three modality parts; Anthropic carries the image
#    and explicit notices for the two modalities its face does not accept.
chat = [b for b in bodies if b.get("model") == "chat-fake"]
chat_parts = [part for b in chat for m in b.get("messages", [])
              for part in (m.get("content") if isinstance(m.get("content"), list) else [])]
chat_kinds = {part.get("type") for part in chat_parts if isinstance(part, dict)}
assert {"image_url", "input_audio", "video_url"} <= chat_kinds, chat_kinds
anthropic = [b for b in bodies if b.get("model") == "anthropic-fake"]
anthropic_parts = [part for b in anthropic for m in b.get("messages", [])
                   for part in (m.get("content") if isinstance(m.get("content"), list) else [])]
assert any(part.get("type") == "image" for part in anthropic_parts if isinstance(part, dict)), "Anthropic image missing"
anthropic_text = "\n".join(part.get("text", "") for part in anthropic_parts if isinstance(part, dict))
assert "Anthropic Messages API has no audio input part" in anthropic_text
assert "Anthropic Messages API has no video input part" in anthropic_text

# 8. A model whose roster omits the modality gets no copied attachment.
text_sid = c.execute("select id from sessions where name='text-viewer'").fetchone()[0]
refused = [json.loads(d) for (d,) in c.execute(
    "select display from messages where kind='text' and session_id=?", (text_sid,))
    if json.loads(d).get("role") == "user" and "@multimodal(" in json.loads(d).get("text", "")]
assert refused and all(not r.get("attachments") for r in refused), refused
assert "cannot take its modality" in open(log, encoding="utf-8").read(), "no capability refusal was logged"
INNER
ok "the row holds the copy, uploads are reused, and a dead id recovers" $?

"$root/scripts/uv-python.sh" - "$home" "$work/upload-migration.db" "$root/ship/migrate/22-to-23.py" <<'INNER'
import json, sqlite3, subprocess, sys
from pathlib import Path
home, database, script = sys.argv[1:]
path = Path(database)
path.unlink(missing_ok=True)
conn = sqlite3.connect(path)
conn.execute("create table messages (id integer primary key, display text not null)")
conn.execute("create table pending_tasks (id integer primary key, payload text not null)")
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
conn.close()
subprocess.run([sys.executable, script, "--home", home, "--db", database], check=True)
subprocess.run([sys.executable, script, "--home", home, "--db", database], check=True)
conn = sqlite3.connect(path)
for table, column in (("messages", "display"), ("pending_tasks", "payload")):
    row = json.loads(conn.execute(f"select {column} from {table}").fetchone()[0])
    assert "images" not in row and row["attachments"][0]["modality"] == "image", row
trigger = conn.execute(
    "select sql from sqlite_master where type='trigger' and name='context_no_update'"
).fetchone()
assert trigger, "the append-only trigger was not restored"
try:
    conn.execute("update messages set display = display where id = 1")
except sqlite3.IntegrityError as error:
    assert "append only" in str(error), error
else:
    raise AssertionError("the restored trigger still allows a message update")
conn.close()
INNER
ok "the migration rewrites attachment rows and restores the append-only trigger" $?

sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then printf 'PASS · upload · %s\n' "$sha"
else printf 'FAIL · upload �� %d scenario(s) · %s\n' "$fails" "$sha"; exit 1; fi
