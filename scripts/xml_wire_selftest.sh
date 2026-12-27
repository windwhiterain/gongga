#!/usr/bin/env bash
# The XML result projection on a real turn: every tool result is the XML envelope (string
# values verbatim in CDATA, a literal "]]>" split), with no JSON/unescape projection left.
# One verdict line at the end.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1
mkdir -p "$root/.dev"
work=$(mktemp -d "$root/.dev/xml-wire-XXXXXX") || exit 1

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
wait_tcp() { for _ in $(seq 1 150); do dial_ready "$1" && return 0; sleep 0.2; done; return 1; }
serving_home() {
  local posix; posix=$(native "$1")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$1*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
stop_home() {
  local pid
  for pid in $(serving_home "$1"); do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  for _ in $(seq 1 15); do [[ -z "$(serving_home "$1" | tr -d ' ')" ]] && return 0; sleep 0.25; done
}

home="$work/home"; mkdir -p "$home"
cp -r "$root/ship" "$home/ship"
readfile="$work/read.txt"
printf 'line1 "quoted"\nline2 ]]> end\n' > "$readfile"

port=$(free_port); fake_port=$(free_port)
cat > "$work/roster.toml" <<TOML
[[provider]]
id = "fake"
name = "Fake"
key_env = "FAKE_API_KEY"
cache_ttl_secs = 0
  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:$fake_port/v1"
  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  tier = "flash"
  context = 100000
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
  modalities = ["text"]
TOML

pids=()
cleanup() {
  stop_home "$home"
  for p in "${pids[@]}"; do alive "$p" && taskkill //PID "$p" //F >/dev/null 2>&1; done
  sleep 1
  if [[ -n "${KEEP:-}" ]]; then printf 'kept %s\n' "$work" >&2; return 0; fi
  rm -rf "$work" 2>/dev/null || echo "note: $work is held by a process" >&2
}
trap cleanup EXIT

flog="$work/fake.log"; slog="$work/server.log"
args="{\"path\":\"$(native "$readfile")\"}"
env -u GONGGA_PROVIDERS_CATALOG FAKE_LLM_TOOL=read FAKE_LLM_TOOL_ARGS="$args" \
  "$root/scripts/uv-python.sh" "$root/scripts/fake_llm.py" "$fake_port" >"$flog" 2>&1 &
pids+=("$!")
wait_tcp "$fake_port" || { echo "fake endpoint never answered" >&2; tail -20 "$flog" >&2; exit 1; }

env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION \
  -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
  GONGGA_PROVIDERS_CATALOG="$work/roster.toml" FAKE_API_KEY=sk-fake \
  "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$slog" 2>&1 &
for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
http=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
[[ -n "$http" ]] || { echo "no http endpoint; server log:" >&2; tail -20 "$slog" >&2; exit 1; }
wait_tcp "${http##*:}" || { echo "server never listened on $http" >&2; tail -20 "$slog" >&2; exit 1; }

cli=("$home/bin/gongga-cli" --home "$home" --server "$http")
"${cli[@]}" '{"name":"set_session","args":{"id":"reader","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$root")"'"}}}}' >/dev/null 2>&1
"${cli[@]}" '{"name":"send_message","args":{"session":"reader","message":"run the tool and answer"}}' >/dev/null 2>&1
for _ in $(seq 1 40); do grep -q 'turn end session=reader' "$slog" && break; sleep 0.5; done

"$root/scripts/uv-python.sh" - "$home/gongga.db" <<'PY'
import json, sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
out = json.loads(c.execute("select content from messages where kind='tool_result' order by id desc limit 1").fetchone()[0]).get("output", "")
assert out.startswith("<tool_result>"), f"the result is not the XML envelope: {out[:80]!r}"
assert "<text><![CDATA[" in out, f"the text is not verbatim CDATA: {out[:200]!r}"
assert 'line1 "quoted"' in out, "the quote reached the wire raw"
assert "line2 ]]]]><![CDATA[> end" in out, "a literal ]]> was not split in CDATA"
assert "<unescape" not in out, "the JSON/unescape projection must be gone"
PY
rc=$?
if [[ $rc -eq 0 ]]; then
  sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
  printf 'PASS · xml-wire · %s\n' "$sha"
else
  echo 'FAIL · xml-wire'
fi
exit $rc