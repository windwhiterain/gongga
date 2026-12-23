#!/usr/bin/env bash
# The handover's destructive paths: `clean` ends the successors nobody will swap,
# and must never end anything a `taskkill /T` from the server would take with it;
# the generated launcher's hung-stop escalation force-ends one exact stuck shape.
#
# Four shapes, measured on this machine rather than imagined -- and the measurement
# is why each one is what it is:
#
#   1. the ordinary Windows handover. `exec` of a native exe leaves the launcher bash
#      *dead*, so `launch.pid` names a pid that is gone and the server records it only
#      as a stale parent. Nothing to kill, and nothing may be killed.
#   2. a launcher that kept the server's pid, which is what unix `exec` leaves. Record
#      it as the server's own pid and `clean` must keep it -- that is the shape that
#      made `clean` dangerous before this test existed.
#   3. a superseded waiter that serves nothing. That one is ended.
#   4. the hung stop (2026-12-23): the old server released its port but its pid never
#      exits. The launcher force-ends that shape after a grace, behind an image-name
#      guard that refuses a recycled foreign pid, and without /T so relays survive.
#
# Shape 4b starts its worker directly from bash, so its parent is not a same-image
# supervisor. The launcher consults only the direct CIM ParentProcessId for that branch;
# it never walks an ancestor chain and never uses taskkill /T.
#
# Every process is a stand-in started here, and every pid is read from the process
# table by program name plus a marker in its arguments -- never `$!`, which is an
# MSYS number `taskkill` does not take.
#
# One line of verdict at the end; `-v` keeps the scratch and shows each clean.
set -uo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
evolve="$root/.agents/skills/evolve/evolve.sh"
verbose=${1:-}
started=$(date +%s)

say() { [[ "$verbose" == "-v" ]] && printf '%s\n' "$*"; return 0; }
fails=0
ok() { if [[ "$2" == 0 ]]; then printf '  ok   %s\n' "$1"; else printf '  FAIL %s\n' "$1"; fails=$((fails + 1)); fi; }
[[ -f "$evolve" ]] || { echo "no $evolve" >&2; exit 1; }

tag="evolve-selftest-$$"
run="$root/.dev/$tag"
home="$run/home"
mkdir -p "$run" "$home"

# The stand-in server: `sleep` under a name this run owns, so the process table can
# be asked for it and nothing else on the machine answers.
fake="$run/gongga-fake-server-$tag.exe"
cp "$(command -v sleep).exe" "$fake" 2>/dev/null || cp "$(command -v sleep)" "$fake"

# A pid from the process table, by program name and a marker in its arguments.
#
# The name is not decoration: this function's own `powershell` carries the marker in
# its command line, so filtering on the marker alone finds the query, not the process
# (measured: it reported an exited powershell as the launcher).
win_pid_of() { # name marker
  powershell -NoProfile -Command \
    "Get-CimInstance Win32_Process -Filter \"Name='$1'\" | Where-Object { \$_.CommandLine -like '*$2*' } | ForEach-Object { \$_.ProcessId }" \
    2>/dev/null | tr -d '\r' | head -n 1
}
parent_of_win() {
  powershell -NoProfile -Command \
    "(Get-CimInstance Win32_Process -Filter 'ProcessId=$1').ParentProcessId" \
    2>/dev/null | tr -d '\r' | grep -E '^[0-9]+$' | head -n 1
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

pids=()
cleanup() {
  for pid in "${pids[@]}"; do alive "$pid" && taskkill //PID "$pid" //T //F >/dev/null 2>&1; done
  sleep 1
  [[ "$verbose" == "-v" ]] || rm -rf "$run"
}
trap cleanup EXIT

clean() { GONGGA_EVOLVE_RUN="$run" GONGGA_HOME="$home" bash "$evolve" clean 2>&1; }

# ---- shape 1: the launcher is dead, and its pid is only the server's stale parent
cat > "$run/dead-$tag.sh" <<DEAD
#!/usr/bin/env bash
exec "$fake" 300
DEAD
chmod +x "$run/dead-$tag.sh"
bash "$run/dead-$tag.sh" >/dev/null 2>&1 </dev/null &
sleep 2
server_pid=$(win_pid_of "gongga-fake-server-$tag.exe" "gongga-fake-server-$tag.exe")
[[ -n "${server_pid:-}" ]]
ok "a stand-in server is running (pid ${server_pid:-none})" $?
pids+=("$server_pid")
stale=$(parent_of_win "$server_pid")
[[ -n "$stale" ]] && ! alive "$stale"
ok "its launcher is dead and recorded only as a stale parent (pid ${stale:-none})" $?
echo "$stale" > "$run/evolve-20200101-000000-launch.pid"
echo "$server_pid" > "$home/server.lock"
echo "20200101-999999" > "$run/evolve-current"

out=$(clean); say "$out"
grep -q "0 killed" <<<"$out"
ok "a dead launcher is no candidate" $?
alive "$server_pid"
ok "and the server it started is untouched" $?

# Shape 1 has said what it had to say; end its stand-in so shape 2 has one server to
# find by name (the query takes the first match, and an older one is a different test).
taskkill //PID "$server_pid" //T //F >/dev/null 2>&1
sleep 1
! alive "$server_pid"
ok "the stand-in is ended by this script, not by clean" $?

# ---- shape 2a: the launcher kept the server's pid (unix `exec`)
cat > "$run/kept-$tag.sh" <<KEPT
#!/usr/bin/env bash
sleep 300
KEPT
chmod +x "$run/kept-$tag.sh"
bash "$run/kept-$tag.sh" >/dev/null 2>&1 </dev/null &
kept_pid=$(wait_pid bash.exe "kept-$tag.sh")
[[ -n "${kept_pid:-}" ]]
ok "a stand-in server is running (pid ${kept_pid:-none})" $?
pids+=("$kept_pid")
echo "$kept_pid" > "$home/server.lock"
echo "$kept_pid" > "$run/evolve-20200101-000001-launch.pid"
echo "20200101-999999" > "$run/evolve-current"

out=$(clean); say "$out"
grep -q "keep    20200101-000001 (pid $kept_pid is the server or the process it hangs from)" <<<"$out"
ok "clean keeps the launcher that holds the server's pid" $?
alive "$kept_pid"; ok "that process is still running" $?

# ---- shape 2b: a live parent, which is the branch `p = server_pid` cannot cover.
#
# Both ends native, because that is the only parent link this platform records
# truthfully: a `powershell` that starts the stand-in and waits for it is the same
# shape a bundle leaves when it spawns the program it carries -- and `taskkill /T` on
# it takes the server with it.
cat > "$run/parent-$tag.ps1" <<'PS1'
param([string]$Exe)
$child = Start-Process -FilePath $Exe -ArgumentList 300 -PassThru
Wait-Process -Id $child.Id
PS1
powershell -NoProfile -ExecutionPolicy Bypass -File "$run/parent-$tag.ps1" -Exe "$fake" >/dev/null 2>&1 </dev/null &
parent_pid=$(wait_pid powershell.exe "parent-$tag.ps1")
[[ -n "${parent_pid:-}" ]]
ok "a launcher is alive (pid ${parent_pid:-none})" $?
pids+=("$parent_pid")
child_pid=$(win_pid_of "gongga-fake-server-$tag.exe" "gongga-fake-server-$tag.exe")
[[ -n "${child_pid:-}" && "$child_pid" != "$parent_pid" ]]
ok "with a server below it (pid ${child_pid:-none})" $?
pids+=("$child_pid")
[[ "$(parent_of_win "$child_pid")" == "$parent_pid" ]]
ok "and it is that server's parent" $?
echo "$child_pid" > "$home/server.lock"
echo "$parent_pid" > "$run/evolve-20200101-000001-launch.pid"

out=$(clean); say "$out"
grep -q "keep    20200101-000001 (pid $parent_pid is the server or the process it hangs from)" <<<"$out"
ok "clean keeps a launcher the server hangs from" $?
alive "$parent_pid"; ok "that launcher is still running" $?
alive "$child_pid"; ok "and so is the server below it" $?

# ---- shape 3: a superseded waiter, serving nothing
cat > "$run/waiter-$tag.sh" <<WAIT
#!/usr/bin/env bash
sleep 300
WAIT
chmod +x "$run/waiter-$tag.sh"
bash "$run/waiter-$tag.sh" >/dev/null 2>&1 </dev/null &
waiter_pid=$(wait_pid bash.exe "waiter-$tag.sh")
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
alive "$child_pid"
ok "the server is still running after it" $?
grep -q "1 killed, 0 left running, 1 kept" <<<"$out"
ok "and the summary counts what it kept" $?

# ---- shape 4: a hung stop frees the port but leaves the server pid alive.
#
# The wait keeps no time budget while the port stays bound; once it is free, a
# pid that lingers past the grace is the runtime-drop hang (2026-12-23), and
# the generated launcher force-ends it -- behind the image-name guard and
# without /T, so detached relays survive. The grace is shortened through the
# GONGGA_EVOLVE_HUNG_GRACE seam the generated launcher documents.
# Bind a throwaway UDP socket to an ephemeral port and report it. The obvious
# `New-Object UdpClient([IPAddress]::Loopback, 0)` does not bind the local port
# it suggests under Windows PowerShell 5.1: overload resolution leaves a
# connected ephemeral socket instead, so netstat never sees the chosen port as
# a local address. Bind an explicit IPEndPoint.
free_port() {
  powershell -NoProfile -Command \
    '$u = New-Object System.Net.Sockets.UdpClient; $u.Client.Bind((New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Loopback, 0))); $u.Client.LocalEndPoint.Port' \
    2>/dev/null | tr -d '\r' | grep -E '^[0-9]+$' | head -n 1
}

# Render one launcher through the real write_launcher without paying for a
# stage build: source evolve.sh in a subshell (its dispatch is direct-exec
# guarded) and call the writer. Args: stamp old_pid bind old_dir exe.
render_launcher() {
  GONGGA_EVOLVE_RUN="$run" GONGGA_HOME="$home" GONGGA_SERVER="$3" bash -c '
    source "$1"
    write_launcher "$2" "$6" "$3" 0 "" "$5"
  ' _ "$evolve" "$1" "$2" "$3" "$4" "$5"
}

# -- shape 4a: a recycled pid whose image is not the server is never killed.
guard_stamp="20200101-000004"
guard_port="$(free_port)"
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
mkdir -p "$run/evolve-lease"
guard_launcher="$(render_launcher "$guard_stamp" "$guard_pid" "127.0.0.1:$guard_port" "$run" "$guard_victim")"
[[ -s "$guard_launcher" ]]
ok "the guard-case launcher was generated and parses" $?
GONGGA_EVOLVE_HUNG_GRACE=1 bash "$guard_launcher" >"$run/guard-out.log" 2>&1 &
guard_launcher_pid=$(wait_pid bash.exe "evolve-$guard_stamp-launch.sh")
[[ -n "${guard_launcher_pid:-}" ]]
pids+=("$guard_launcher_pid")
sleep 4
alive "$guard_pid"
ok "the image-name guard refuses to kill a non-server pid" $?
grep -q "is not gongga-server" "$run/guard-out.log"
ok "and the refusal is logged" $?
taskkill //PID "$guard_launcher_pid" //T //F >/dev/null 2>&1 || true
taskkill //PID "$guard_pid" //T //F >/dev/null 2>&1 || true

# -- shape 4b: port stays bound -> no kill; port released and pid lingers ->
# -- the launcher force-ends it and takes the home.
hung_stamp="20200101-000005"
hung_port="$(free_port)"
[[ -n "$hung_port" && "$hung_port" != "$guard_port" ]]
ok "a second free port is selected for the hung-stop case" $?
hung_server="$run/gongga-server.exe"
cp "$(command -v sleep).exe" "$hung_server" 2>/dev/null || cp "$(command -v sleep)" "$hung_server"
# The holder records its own Windows pid: wait_pid for a powershell marker can
# match the query process itself (its command line carries the same marker).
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
  if [ -s "$run/holder.pid" ]; then holder_pid="$(tr -d '\r ' < "$run/holder.pid")"; break; fi
  sleep 0.2
done
[[ "$holder_pid" =~ ^[0-9]+$ ]]
ok "the socket holder started (pid ${holder_pid:-none})" $?
pids+=("$holder_pid")
# Cold PowerShell plus a loaded machine can take several seconds to bind; the
# readiness budget is time-based, not a fixed small number of fast ticks.
bound=0
for _ in $(seq 1 80); do
  bound=$(netstat -ano 2>/dev/null | awk -v port=":$hung_port" '$2 ~ (port "$") { n++ } END { print n + 0 }')
  [ "$bound" -ge 1 ] && break
  sleep 0.25
done
[ "$bound" -ge 1 ]
ok "a stand-in socket holds port $hung_port while the shutdown is healthy" $?
"$hung_server" 300 >/dev/null 2>&1 </dev/null &
# The marker is this run's unique tag, never the bare image name: a real
# gongga-server.exe can be live on this machine from another worktree, and a
# bare-name lookup could resolve to it.
hung_pid=$(wait_pid gongga-server.exe "$tag")
[[ -n "${hung_pid:-}" ]]
ok "a hung old server stand-in is running (pid ${hung_pid:-none})" $?
hung_cmd=$(powershell -NoProfile -Command \
  "(Get-CimInstance Win32_Process -Filter 'ProcessId=$hung_pid').CommandLine" \
  2>/dev/null | tr -d '\r')
if [[ "$hung_cmd" != *"$tag"* ]]; then
  # Hard stop before any generated launcher holds this pid: its escalation
  # force-ends a gongga-server image, so a wrong resolution could kill the real one.
  printf 'refusing: resolved pid %s command line is not this stand-in:\n%s\n' "$hung_pid" "$hung_cmd" >&2
  exit 1
fi
pids+=("$hung_pid")
echo "$hung_stamp" > "$run/evolve-current"
hung_launcher="$(render_launcher "$hung_stamp" "$hung_pid" "127.0.0.1:$hung_port" "$run" "$hung_server")"
[[ -s "$hung_launcher" ]]
ok "the hung-stop launcher was generated and parses" $?
GONGGA_EVOLVE_HUNG_GRACE=2 bash "$hung_launcher" >"$run/hung-out.log" 2>&1 &
hung_launcher_pid=$(wait_pid bash.exe "evolve-$hung_stamp-launch.sh")
[[ -n "${hung_launcher_pid:-}" ]]
pids+=("$hung_launcher_pid")
sleep 4
alive "$hung_pid"
ok "the server is not force-ended while its port stays bound" $?
# The release: the socket is gone but the frozen pid remains, the incident shape.
taskkill //PID "$holder_pid" //F >/dev/null 2>&1 || true
served="$run/evolve-$hung_stamp-launch.served"
for _ in $(seq 1 30); do
  [ -f "$served" ] && break
  sleep 1
done
[ -f "$served" ]
ok "the successor takes the home after the hung pid is force-ended" $?
sleep 1
! alive "$hung_pid"
ok "the hung server pid is gone" $?
grep -q "stayed alive for 2s" "$run/hung-out.log"
ok "the escalation logs the hung shape and its grace" $?
grep -q "force-ended hung old server pid $hung_pid" "$run/hung-out.log"
ok "and the launcher force-ended that worker" $?

elapsed=$(( $(date +%s) - started ))
sha=$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo unknown)
if [[ $fails == 0 ]]; then
  printf 'PASS · %ss · %s\n' "$elapsed" "$sha"
else
  printf 'FAIL · %s check(s) red · %ss · %s\n' "$fails" "$elapsed" "$sha"
fi
[[ $fails == 0 ]]
