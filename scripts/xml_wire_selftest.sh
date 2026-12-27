#!/usr/bin/env bash
# The XML result wire on a real turn. A home with [tools] tool_wire = "xml" renders a
# tool result as an XML envelope with the output verbatim in CDATA -- a literal "]]>"
# split so it cannot close the section -- and a JSON home keeps the JSON plus unescape
# envelope. One verdict line at the end; `-v` prints both wire strings.
set -uo pipefail

native() { cygpath -m "$1" 2>/dev/null || printf '%s' "$1"; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1
mkdir -p "$root/.dev"
work=$(mktemp -d "$root/.dev/xml-wire-XXXXXX") || exit 1
verbose=${1:-}
say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }

alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
pid_of() { tr -d '\r\n' < "$1" 2>/dev/null; }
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
# Every process serving THIS home, whatever pid it re-exec'd into: matched by `--home`
# in its command line, never by image name. The server re-execs, so the pid in
# server.lock is not the one that holds `gongga.db`.
serving_home() {
  local posix; posix=$(native "$1")
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process | Where-Object { \$_.CommandLine -like '*--home *$posix*' -or \$_.CommandLine -like '*--home *$1*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | tr '\n' ' '
}
# Stops every process on a home and waits for the database to be released before a rm.
stop_home() {
  local pid
  for pid in $(serving_home "$1"); do
    alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1
  done
  for _ in $(seq 1 15); do [[ -z "$(serving_home "$1" | tr -d ' ')" ]] && return 0; sleep 0.25; done
}

# The read file: a quote, two newlines, and a literal CDATA closer.
readfile="$work/read.txt"
printf 'line1 "quoted"\nline2 ]]> end\n' > "$readfile"

pids=()
cleanup() {
  local d p
  for d in "$work"/home-*; do stop_home "$d"; done
  for p in "${pids[@]}"; do alive "$p" && taskkill //PID "$p" //F >/dev/null 2>&1; done
  sleep 1
  if [[ -n "${KEEP:-}" ]]; then printf 'kept %s\n' "$work" >&2; return 0; fi
  rm -rf "$work" 2>/dev/null || echo "note: $work is held by a process" >&2
}
trap cleanup EXIT

run_wire() { # wire -> writes the stored wire_output to $work/$wire.wire, returns 0/1
  local wire=$1
  local home="$work/home-$wire"
  local workd="$work/$wire"
  mkdir -p "$home" "$workd"
  cp -r "$root/ship" "$home/ship"
  # The content config is the home's own config; state the wire on its [tools] table.
  sed -i "/^\[tools\]\$/a tool_wire = \"$wire\"" "$home/ship/config/config.toml" || return 1
  local port fake_port
  port=$(free_port); fake_port=$(free_port)
  cat > "$workd/roster.toml" <<TOML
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
  local args flog="$workd/fake.log" slog="$workd/server.log"
  args="{\"path\":\"$(native "$readfile")\"}"
  env -u GONGGA_PROVIDERS_CATALOG FAKE_LLM_TOOL=read FAKE_LLM_TOOL_ARGS="$args" \
    "$root/scripts/uv-python.sh" "$root/scripts/fake_llm.py" "$fake_port" >"$flog" 2>&1 &
  local fake_pid=$!; pids+=("$fake_pid")
  wait_tcp "$fake_port" || { echo "fake endpoint never answered" >&2; tail -20 "$flog" >&2; return 1; }
  env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
    -u GONGGA_HOME -u GONGGA_HTTP -u GONGGA_SERVER -u GONGGA_BIND -u GONGGA_KEY -u GONGGA_SESSION \
    -u GONGGA_CLI -u GONGGA_REMOTE -u GONGGA_REMOTE_CWD \
    GONGGA_PROVIDERS_CATALOG="$workd/roster.toml" FAKE_API_KEY=sk-fake \
    "$bin/gongga-server.exe" --home "$home" --bind "127.0.0.1:$port" --log info >>"$slog" 2>&1 &
  for _ in $(seq 1 150); do [[ -s "$home/server.http" ]] && break; sleep 0.2; done
  local http; http=$(tr -d '\r\n' < "$home/server.http" 2>/dev/null || true)
  [[ -n "$http" ]] || { echo "no http endpoint; server log:" >&2; tail -20 "$slog" >&2; return 1; }
  wait_tcp "${http##*:}" || { echo "server never listened on $http" >&2; tail -20 "$slog" >&2; return 1; }
  local cli=("$home/bin/gongga-cli" --home "$home" --server "$http")
  "${cli[@]}" '{"name":"set_session","args":{"id":"reader","config":{"model_config":{"model":"fake/flash-fake"},"workspace":{"cwd":"'"$(native "$root")"'"}}}}' >/dev/null 2>&1
  "${cli[@]}" '{"name":"send_message","args":{"session":"reader","message":"run the tool and answer"}}' >/dev/null 2>&1
  for _ in $(seq 1 40); do grep -q 'turn end session=reader' "$slog" && break; sleep 0.5; done
  "$root/scripts/uv-python.sh" - "$home/gongga.db" "$work/$wire.wire" <<'PY' || return 1
import json, sqlite3, sys
c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
row = c.execute("select content from messages where kind='tool_result' order by id desc limit 1").fetchone()
d = json.loads(row[0]) if row else {}
open(sys.argv[2], "w").write(d.get("output", "") if isinstance(d, dict) else "")
PY
  stop_home "$home"
  alive "$fake_pid" && taskkill //PID "$fake_pid" //F >/dev/null 2>&1
  return 0
}

run_wire xml || { echo "FAIL · xml-wire · setup" ; exit 1; }
run_wire json || { echo "FAIL · xml-wire · setup" ; exit 1; }
say "XML: $(cat "$work/xml.wire")"
say "JSON: $(cat "$work/json.wire")"

"$root/scripts/uv-python.sh" - "$work/xml.wire" "$work/json.wire" <<'PY'
import sys
xml = open(sys.argv[1]).read()
json = open(sys.argv[2]).read()
assert xml.startswith("<tool_result>"), f"xml does not open the envelope: {xml[:80]!r}"
assert "<text><![CDATA[" in xml, f"the text is not verbatim CDATA: {xml[:200]!r}"
assert 'line1 "quoted"' in xml, "the quote reached the wire raw"
assert "line2 ]]]]><![CDATA[> end" in xml, "a literal ]]> was not split in CDATA"
assert "<unescape /message/text" in json, f"json wire lacks the unescape marker: {json[:200]!r}"
assert 'line1 "quoted"' in json, "json wire lost the raw text below the envelope"
assert json.lstrip().startswith("{"), f"json wire is not an envelope: {json[:80]!r}"
PY
rc=$?
if [[ $rc -eq 0 ]]; then
  sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
  printf 'PASS · xml-wire · %s\n' "$sha"
else
  echo 'FAIL · xml-wire'
fi
exit $rc