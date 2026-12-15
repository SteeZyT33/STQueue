# Only query the running guest. Never source a profile or execute detected tools.
set -eu
export LC_ALL=C PATH=/usr/sbin:/usr/bin:/sbin:/bin
for pair in git:git node:node python:python3 rust:rustc pwsh:pwsh dotnet:dotnet java:java; do
  tool=$(printf %s "$pair" | cut -d: -f2)
  for dir in /usr/bin /usr/local/bin /opt/microsoft/powershell/7 /opt/dotnet /opt/cargo/bin; do
    if [ -x "$dir/$tool" ]; then printf 'Tool=%s\n' "$pair"; break; fi
  done
done
if pgrep -x Runner.Worker >/dev/null; then
  printf 'Worker=busy\n'
elif [ "$?" -eq 1 ]; then
  printf 'Worker=idle\n'
fi
df -Pk /opt | awk 'NR==2 { printf "Disk=%d\n",$4/1048576 }'
awk '/^MemAvailable:/ { printf "Memory=%d\n",$2/1048576 }' /proc/meminfo
units=$(systemctl list-unit-files --type=service --no-legend --no-pager --plain 'actions.runner.*.service' 'stqueue-*.service')
set -f
set -- $(printf '%s\n' "$units" | awk '$1 ~ /^(actions\.runner\.|stqueue-)[a-zA-Z0-9._-]+\.service$/ {print $1}')
if [ "$#" -gt 0 ]; then
  systemctl show --no-pager --all -p Id,User,WorkingDirectory,ActiveState,SubState,UnitFileState,MainPID,Result,NRestarts -- "$@"
fi
printf '\nComplete=yes\n'
