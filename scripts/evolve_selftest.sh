#!/usr/bin/env bash
# The handover's destructive paths and one real handover, on the native command.
#
# `evolve clean` must never end anything a kill from the server would take with
# it; the waiter (`gongga-server --evolve-wait`) escalates exactly one hung
# shape; and `evolve stage` + `evolve swap` hand a real temp home from one real
# server to the next.
#
# Shapes, measured on this machine rather than imagined:
#
#   1. a dead pid in a waiter file is no candidate, and the server is untouched.
#   2. a waiter file naming the server's own pid (unix exec) or its live
#      supervisor (the same-image parent) is kept -- a kill aimed at either
#      takes the server down.
#   3. a superseded waiter that serves nothing is ended, pid-only.
#   4. the hung stop (2026-12-23): the port is free but the old pid lingers.
#      4a: a recycled pid whose image is not gongga-server is never killed.
#      4b: a gongga-server image is force-ended after the grace, supervisor
#          first, without /T, and the successor takes the home.
#   5. a real handover: stage answers a receipt and builds behind it, swap
#      answers a receipt and proves the successor on a snapshot before it
#      cancels; each outcome is noticed to the calling session, the successor
#      binds the same address, server.lock names a new pid, and the new server
#      answers the command door.
#
# Every stand-in is started here and found by program name plus a marker in its
# arguments -- never `$!`, which is an MSYS number taskkill does not take. The
# real server's pid comes from server.lock, its supervisor from the OS parent
# link. One line of verdict at the end; `-v` keeps the scratch.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
win_root=$(cygpath -m "$root")
source "$root/scripts/selftest_bin.sh"
bin=$(selftest_bin "$root") || exit 1
server_bin="$bin/gongga-server"; [[ -x "$server_bin" ]] || server_bin="$bin/gongga-server.exe"
verbose=${1:-}
started=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }

tag="evolve-selftest-$$"
run="$root/.dev/$tag"
home="$run/home"
mkdir -p "$run" "$home"
# Mixed spelling (C:/...): native in env vars, which MSYS does not convert,
# and readable by every bash call below.
run=$(cygpath -m "$run")
home=$(cygpath -m "$home")
key="evolve-selftest-key-$$"

# The stand-in server: `sleep` under a name this run owns, so the process table
# can be asked for it and nothing else on the machine answers.
fake="$run/gongga-fake-server-$tag.exe"
cp "$(command -v sleep).exe" "$fake" 2>/dev/null || cp "$(command -v sleep)" "$fake"

win_pid_of() { # name marker
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='$1'\" | Where-Object { \$_.CommandLine -like '*$2*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | head -n 1
}
parent_of_win() { # pid
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').ParentProcessId" \
    2>/dev/null | tr -d '\r' | grep -E '^[0-9]+$' | head -n 1
}
image_path_of() { # pid
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').ExecutablePath" \
    2>/dev/null | tr -d '\r' | sed '/^$/d' | head -n 1
}
alive() { [[ -n "${1:-}" ]] && tasklist //FI "PID eq $1" //NH 2>/dev/null | grep -q "$1"; }
wait_pid() { # name marker
  local pid=""
  for _ in $(seq 1 60); do
    pid=$(win_pid_of "$1" "$2")
    [[ -n "$pid" ]] && { printf '%s' "$pid"; return 0; }
    sleep 0.2
  done
  return 1
}
free_port() {
  powershell -NoProfile -Command \
    '$u = New-Object System.Net.Sockets.UdpClient; $u.Client.Bind((New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Loopback, 0))); $u.Client.LocalEndPoint.Port' \
    2>/dev/null | tr -d '\r' | grep -E '^[0-9]+$' | head -n 1
}

pids=()
kill_server_tree() { # home -- supervisor first: it restarts a worker that dies by a signal
  local worker supervisor
  worker=$(tr -d '\r\n ' < "$1/server.lock" 2>/dev/null || true)
  [[ "$worker" =~ ^[0-9]+$ ]] || return 0
  supervisor=$(parent_of_win "$worker")
  if [[ -n "$supervisor" ]] && alive "$supervisor"; then
    taskkill //PID "$supervisor" //F >/dev/null 2>&1
  fi
  alive "$worker" && taskkill //PID "$worker" //F >/dev/null 2>&1
}
cleanup() {
  kill_server_tree "$home"
  for pid in "${pids[@]:-}"; do
    [[ -n "$pid" ]] && alive "$pid" && taskkill //PID "$pid" //F >/dev/null 2>&1
  done
  sleep 1
  [[ "$verbose" == "-v" ]] || rm -rf "$run"
}
trap cleanup EXIT

cli() { # json -- the home's own command door, readiness and answers alike
  bash "$home/bin/gongga-cli" --home "$home" \
    --server "$(tr -d '\r\n' < "$home/server.http")" --key "$key" "$1" 2>&1
}
wait_cli() {
  for _ in $(seq 1 100); do
    if [[ -f "$home/bin/gongga-cli" && -s "$home/server.http" ]]; then
      cli '{"name":"ls_session","args":{"path":"/"}}' >/dev/null 2>&1 && return 0
    fi
    sleep 0.2
  done
  return 1
}

# ---- one real server on a temp home: the clean shapes read its real pid chain
ship_src="$root/ship"
if [[ ! -d "$ship_src" || -z "$(ls -A "$ship_src" 2>/dev/null)" ]]; then
  common=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir)
  ship_src="$(dirname "$common")/ship"
fi
git clone -q --shared "$ship_src" "$home/ship"
cat > "$run/roster.toml" <<'TOML'
[[provider]]
id = "fake"
name = "Fake"
key_env = "EVOLVE_SELFTEST_KEY"

  [[provider.endpoint]]
  id = "openai"
  api = "openai-responses"
  base_url = "http://127.0.0.1:1/v1"

  [[provider.model]]
  id = "flash-fake"
  name = "Fake Flash"
  context = 100000
  modalities = ["text"]
  price = { input = 0.0, cache_read = 0.0, output = 0.0 }
TOML
port=$(free_port)
[[ -n "$port" ]]
ok "a kernel-assigned port is selected ($port)" $?

(cd "$root" && env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV \
  GONGGA_HOME="$home" GONGGA_KEY="$key" \
  GONGGA_PROVIDERS_CATALOG="$run/roster.toml" GONGGA_MODEL="fake/flash-fake" \
  EVOLVE_SELFTEST_KEY="sk-fake" GONGGA_EVOLVE_RUN="$run" \
  "$server_bin" --home "$home" --bind "127.0.0.1:$port" >"$run/server-a.log" 2>&1 &)
wait_cli
ok "the temp-home server answers its command door" $?
server_pid=$(tr -d '\r\n ' < "$home/server.lock")
[[ "$server_pid" =~ ^[0-9]+$ ]]
ok "server.lock names the worker (pid $server_pid)" $?
supervisor_pid=$(parent_of_win "$server_pid")
[[ -n "$supervisor_pid" ]] && alive "$supervisor_pid"
ok "its supervisor is alive (pid ${supervisor_pid:-none})" $?

clean() { cli '{"name":"evolve","args":{"verb":"clean","root":"'"$win_root"'"}}'; }

# ---- shape 1: a dead pid in a waiter file is no candidate
"$fake" 300 >/dev/null 2>&1 </dev/null &
dead_pid=$(wait_pid "gongga-fake-server-$tag.exe" "gongga-fake-server-$tag.exe")
[[ -n "${dead_pid:-}" ]]
ok "a stand-in ran (pid ${dead_pid:-none})" $?
taskkill //PID "$dead_pid" //F >/dev/null 2>&1
sleep 0.5
echo "$dead_pid" > "$run/evolve-20200101-000000-launch.pid"
echo "$server_pid" > "$home/server.lock"
echo "20200101-999999" > "$run/evolve-current"
out=$(clean); say "$out"
grep -q "0 killed" <<<"$out"
ok "a dead waiter pid is no candidate" $?
alive "$server_pid"
ok "and the server is untouched" $?

# ---- shape 2a: the waiter file holds the server's own pid (unix exec)
echo "$server_pid" > "$run/evolve-20200101-000001-launch.pid"
out=$(clean); say "$out"
grep -q "keep    20200101-000001 (pid $server_pid is the server or the process it hangs from)" <<<"$out"
ok "clean keeps the file that holds the server's pid" $?
alive "$server_pid"; ok "the server is still running" $?

# ---- shape 2b: the waiter file holds the live supervisor the server hangs from
echo "$supervisor_pid" > "$run/evolve-20200101-000001-launch.pid"
out=$(clean); say "$out"
grep -q "keep    20200101-000001 (pid $supervisor_pid is the server or the process it hangs from)" <<<"$out"
ok "clean keeps a waiter file naming the server's supervisor" $?
alive "$supervisor_pid"; ok "the supervisor is still running" $?
alive "$server_pid"; ok "and so is the server below it" $?

# ---- shape 3: a superseded waiter, serving nothing
waiter_exe="$run/waiter-$tag.exe"
cp "$(command -v sleep).exe" "$waiter_exe" 2>/dev/null || cp "$(command -v sleep)" "$waiter_exe"
"$waiter_exe" 300 >/dev/null 2>&1 </dev/null &
waiter_pid=$(wait_pid "waiter-$tag.exe" "waiter-$tag.exe")
[[ -n "${waiter_pid:-}" ]]
ok "a superseded waiter is running (pid ${waiter_pid:-none})" $?
pids+=("$waiter_pid")
echo "$waiter_pid" > "$run/evolve-20200101-000002-launch.pid"
out=$(clean); say "$out"
grep -q "killed  20200101-000002" <<<"$out"
ok "clean ends a waiter nobody will swap" $?
sleep 1
! alive "$waiter_pid"
ok "that waiter is gone" $?
alive "$server_pid"
ok "the server is still running after it" $?
grep -q "1 killed, 0 left running, 1 kept" <<<"$out"
ok "and the summary counts what it kept" $?

out=$(cli '{"name":"evolve","args":{"verb":"status","root":"'"$win_root"'"}}'); say "$out"
grep -q "current: 20200101-999999" <<<"$out"
ok "status reports the current pointer" $?
grep -q "server.lock: $server_pid" <<<"$out"
ok "status reports the home's claim" $?

# ---- request_evolve: a dead or non-TUI owner is refused, not a silent no-op
tui_stand="$run/gongga-tui.exe"
cp "$(command -v sleep).exe" "$tui_stand" 2>/dev/null || cp "$(command -v sleep)" "$tui_stand"
client_stand="$run/gongga-client.exe"
cp "$(command -v sleep).exe" "$client_stand" 2>/dev/null || cp "$(command -v sleep)" "$client_stand"
req_args='"parts":"client,ui","build":"visibility-probe","client":"'"$run/gongga-client.exe"'","tui":"'"$run/gongga-tui.exe"'"'
out=$(cli '{"name":"request_evolve","args":{"owner":"999999999",'"$req_args"'}}'); say "$out"
grep -q 'not alive' <<<"$out"
ok "request_evolve refuses a dead owner" $?
out=$(cli '{"name":"request_evolve","args":{"owner":"'"$supervisor_pid"'",'"$req_args"'}}'); say "$out"
grep -q 'not gongga-tui' <<<"$out"
ok "request_evolve refuses a non-TUI owner" $?

# ---- visibility: session-less records under the implicit caller filter
out=$(cli '{"name":"new_session","args":{"id":"visibility-probe","config":{"model_config":{"model":"fake/flash-fake"}}}}'); say "$out"
"$tui_stand" 300 >/dev/null 2>&1 </dev/null &
tui_pid=$(wait_pid gongga-tui.exe "$tag")
[[ -n "${tui_pid:-}" ]]
ok "a TUI-image stand-in is running (pid ${tui_pid:-none})" $?
pids+=("$tui_pid")
out=$(cli '{"name":"request_evolve","args":{"owner":"'"$tui_pid"'",'"$req_args"'}}'); say "$out"
grep -q 'requested' <<<"$out"
ok "request_evolve accepts a live TUI owner" $?
out=$(GONGGA_SESSION=visibility-probe cli '{"name":"events","args":{"kind":"evolve"}}'); say "$out"
grep -q '"owner":'"$tui_pid" <<<"$out"
ok "the evolve record is visible from a session shell (implicit caller filter)" $?
out=$(GONGGA_SESSION=visibility-probe cli '{"name":"events","args":{"kind":"evolve","session":"visibility-probe"}}'); say "$out"
grep -q 'no rows' <<<"$out"
ok "an explicit session still excludes session-less rows" $?
taskkill //PID "$tui_pid" //F >/dev/null 2>&1

# ---- shape 4: the waiter's hung-stop escalation, driven directly.
# The manifest is the waiter's whole world; paths are spelled for Windows.
runw=$(cygpath -w "$run")
write_manifest() { # stamp old_pid port exe
  printf 'stamp=%s\nserver=%s\nold_pid=%s\nold_bind=127.0.0.1:%s\nold_home=%s\nold_dir=%s\nold_args=%s/args-%s.txt\nclean=0\n' \
    "$1" "$4" "$2" "$3" "$runw" "$runw" "$runw" "$1" \
    > "$run/evolve-$1.txt"
}
start_waiter() { # stamp grace -> the waiter's pid from its own pid file
  rm -f "$run/evolve-$1-launch.pid" "$run/evolve-$1-launch.beat"
  GONGGA_EVOLVE_HUNG_GRACE="$2" "$server_bin" --evolve-wait "$run/evolve-$1.txt" \
    >"$run/waiter-$1.log" 2>&1 &
  local pid=""
  for _ in $(seq 1 60); do
    pid=$(tr -d '\r\n ' < "$run/evolve-$1-launch.pid" 2>/dev/null || true)
    [[ "$pid" =~ ^[0-9]+$ ]] && { printf '%s' "$pid"; return 0; }
    sleep 0.2
  done
  return 1
}

# -- shape 4a: a recycled pid whose image is not the server is never killed.
guard_stamp="20200101-000004"
guard_port=$(free_port)
[[ -n "$guard_port" ]]
ok "a free port is selected for the image-guard case" $?
guard_victim="$run/guard-victim-$tag.exe"
cp "$(command -v sleep).exe" "$guard_victim" 2>/dev/null || cp "$(command -v sleep)" "$guard_victim"
"$guard_victim" 300 >/dev/null 2>&1 </dev/null &
guard_pid=$(wait_pid "guard-victim-$tag.exe" "guard-victim-$tag.exe")
[[ -n "${guard_pid:-}" ]]
ok "a recycled-pid stand-in is running (pid ${guard_pid:-none})" $?
pids+=("$guard_pid")
echo "$guard_stamp" > "$run/evolve-current"
guard_victim_w=$(cygpath -w "$guard_victim")
write_manifest "$guard_stamp" "$guard_pid" "$guard_port" "$guard_victim_w"
printf '300\n' > "$run/args-$guard_stamp.txt"
guard_waiter=$(start_waiter "$guard_stamp" 1)
[[ -n "${guard_waiter:-}" ]]
ok "the guard-case waiter is in its loop (pid ${guard_waiter:-none})" $?
pids+=("$guard_waiter")
sleep 4
alive "$guard_pid"
ok "the image-name guard refuses to kill a non-server pid" $?
grep -q "is not gongga-server" "$run/waiter-$guard_stamp.log"
ok "and the refusal is logged" $?
taskkill //PID "$guard_waiter" //F >/dev/null 2>&1
taskkill //PID "$guard_pid" //F >/dev/null 2>&1

# -- shape 4b: port bound -> no kill; port released and pid lingers -> force-end.
hung_stamp="20200101-000005"
hung_port=$(free_port)
[[ -n "$hung_port" && "$hung_port" != "$guard_port" ]]
ok "a second free port is selected for the hung-stop case" $?
hung_server="$run/gongga-server.exe"
cp "$(command -v sleep).exe" "$hung_server" 2>/dev/null || cp "$(command -v sleep)" "$hung_server"
cat > "$run/hold-$tag.ps1" <<PS
param([int]\$Port)
Set-Content -Path (Join-Path \$PSScriptRoot 'holder.pid') -Value \$PID -Encoding ascii
\$ep = New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Loopback, \$Port)
\$u = New-Object System.Net.Sockets.UdpClient
\$u.Client.Bind(\$ep)
Start-Sleep -Seconds 300
PS
rm -f "$run/holder.pid"
powershell -NoProfile -ExecutionPolicy Bypass -File "$run/hold-$tag.ps1" -Port "$hung_port" \
  >/dev/null 2>&1 </dev/null &
holder_pid=""
for _ in $(seq 1 50); do
  if [[ -s "$run/holder.pid" ]]; then holder_pid=$(tr -d '\r ' < "$run/holder.pid"); break; fi
  sleep 0.2
done
[[ "$holder_pid" =~ ^[0-9]+$ ]]
ok "the socket holder started (pid ${holder_pid:-none})" $?
pids+=("$holder_pid")
bound=0
for _ in $(seq 1 80); do
  bound=$(netstat -ano 2>/dev/null | awk -v port=":$hung_port" '$2 ~ (port "$") { n++ } END { print n + 0 }')
  [[ "$bound" -ge 1 ]] && break
  sleep 0.25
done
[[ "$bound" -ge 1 ]]
ok "a stand-in socket holds port $hung_port while the shutdown is healthy" $?
"$hung_server" 300 >/dev/null 2>&1 </dev/null &
# The marker is this run's stand-in path, never the bare image name: the real
# temp-home server is also gongga-server.exe with this tag in its command line,
# and a real server from another worktree could be live on this machine.
hung_marker="$tag\\gongga-server.exe"
hung_pid=$(wait_pid gongga-server.exe "$hung_marker")
[[ -n "${hung_pid:-}" ]]
ok "a hung old server stand-in is running (pid ${hung_pid:-none})" $?
hung_cmd=$(powershell -NoProfile -Command \
  "(Get-CimInstance Win32_Process -Filter 'ProcessId=$hung_pid').CommandLine" \
  2>/dev/null | tr -d '\r')
if [[ "$hung_cmd" != *"$hung_marker"* ]]; then
  printf 'refusing: resolved pid %s command line is not this stand-in:\n%s\n' "$hung_pid" "$hung_cmd" >&2
  exit 1
fi
pids+=("$hung_pid")
echo "$hung_stamp" > "$run/evolve-current"
hung_server_w=$(cygpath -w "$hung_server")
write_manifest "$hung_stamp" "$hung_pid" "$hung_port" "$hung_server_w"
# The successor sleeps briefly and exits on its own: nothing to clean up.
printf '3\n' > "$run/args-$hung_stamp.txt"
hung_waiter=$(start_waiter "$hung_stamp" 2)
[[ -n "${hung_waiter:-}" ]]
ok "the hung-stop waiter is in its loop (pid ${hung_waiter:-none})" $?
pids+=("$hung_waiter")
sleep 4
alive "$hung_pid"
ok "the server is not force-ended while its port stays bound" $?
# The release: the socket is gone but the frozen pid remains, the incident shape.
taskkill //PID "$holder_pid" //F >/dev/null 2>&1
served="$run/evolve-$hung_stamp-launch.served"
for _ in $(seq 1 30); do
  [[ -f "$served" ]] && break
  sleep 1
done
[[ -f "$served" ]]
ok "the successor takes the home after the hung pid is force-ended" $?
sleep 1
! alive "$hung_pid"
ok "the hung server pid is gone" $?
grep -q "stayed alive for 2s" "$run/waiter-$hung_stamp.log"
ok "the escalation logs the hung shape and its grace" $?
grep -q "force-ended hung old server pid $hung_pid" "$run/waiter-$hung_stamp.log"
ok "and the waiter force-ended that worker" $?
grep -q "successor started as pid" "$run/waiter-$hung_stamp.log"
ok "the successor was started with the old argv" $?

# ---- shape 5: a real handover on the temp home.
cli '{"name":"new_session","args":{"id":"evolve-selftest","config":{"model_config":{"model":"fake/flash-fake"}}}}' >/dev/null 2>&1
out=$(GONGGA_SESSION=evolve-selftest cli '{"name":"evolve","args":{"verb":"stage","root":"'"$win_root"'"}}'); say "$out"
stamp=$(grep -oE 'next: evolve swap [0-9]{8}-[0-9]{6}' <<<"$out" | awk '{print $4}')
[[ -n "${stamp:-}" ]]
ok "stage answers a receipt naming the stamp before it builds (stamp ${stamp:-none})" $?
notice=""
for _ in $(seq 1 600); do
  notice=$(cli '{"name":"get_trajectory","args":{"session":"evolve-selftest","range":"1:"}}' 2>/dev/null || true)
  grep -q "evolve stage $stamp finished" <<<"$notice" && break
  sleep 0.5
done
grep -q "evolve stage $stamp finished" <<<"$notice"
ok "the build ran behind the answer and noticed its outcome to the session" $?
[[ -f "$run/evolve-$stamp/gongga-server.exe" ]]
ok "the staged binaries are beside the manifest" $?
out=$(GONGGA_SESSION=evolve-selftest cli '{"name":"evolve","args":{"verb":"swap","stamp":"'"$stamp"'","root":"'"$win_root"'"}}'); say "$out"
grep -q "started in the background" <<<"$out"
ok "swap answers a receipt before the proof runs" $?
new_pid=""
for _ in $(seq 1 100); do
  new_pid=$(cat "$home/server.lock" 2>/dev/null | tr -d '\r\n ' || true)
  [[ "$new_pid" =~ ^[0-9]+$ && "$new_pid" != "$server_pid" ]] && alive "$new_pid" && break
  new_pid=""
  sleep 0.2
done
[[ -n "$new_pid" ]]
ok "server.lock names the successor (pid ${new_pid:-none})" $?
! alive "$server_pid"
ok "the old worker is gone" $?
! alive "$supervisor_pid"
ok "the old supervisor left with it" $?
new_image=$(image_path_of "$new_pid")
staged_image=$(cygpath -w "$run/evolve-$stamp/gongga-server.exe")
[[ "$(printf '%s' "$new_image" | tr '[:upper:]' '[:lower:]')" == "$(printf '%s' "$staged_image" | tr '[:upper:]' '[:lower:]')" ]]
ok "the successor runs the staged binary ($new_image)" $?
wait_cli
ok "the successor answers the command door on the same home" $?
notice=""
for _ in $(seq 1 60); do
  notice=$(cli '{"name":"get_trajectory","args":{"session":"evolve-selftest","range":"1:"}}' 2>/dev/null || true)
  grep -q "cancelling now" <<<"$notice" && break
  sleep 0.5
done
grep -q "cancelling now" <<<"$notice"
ok "the swap outcome was noticed before the cancel and kept by the successor" $?
[[ ! -d "$run/evolve-lease" ]]
ok "the lease went with the handover" $?
out=$(cli '{"name":"evolve","args":{"verb":"status","root":"'"$win_root"'"}}'); say "$out"
grep -q "server.lock: $new_pid" <<<"$out"
ok "status on the successor reports the new claim" $?

elapsed=$(( $(date +%s) - started ))
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then
  printf 'PASS · evolve · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · evolve · %s check(s) red · %ss · %s\n' "$fails" "$elapsed" "$sha"
fi
[[ $fails == 0 ]]