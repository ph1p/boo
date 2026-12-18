#!/bin/bash
# Retake the landing page screenshots (hero, agents, git; Boo Dark and Boo
# Light) and write them as webp to documentation/public/landing/img/.
#
# macOS only. Run it from a terminal that has Screen Recording permission.
# It builds boo-gui and boo, starts a demo Boo with its own HOME and socket
# in a temp folder, and stops only the processes it started.
#
# usage: scripts/landing-shots/shoot.sh
# env:   WAIT=<seconds> to give the demo longer to settle (default 9)
set -u

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=$ROOT/documentation/public/landing/img
WAIT=${WAIT:-9}
P3=AAAAAAAA-0000-0000-0000-000000000003 # bottom-right pane: panels open beside it

# Keep a copy of everything this run prints, the demo's log included on failure.
LOG=$ROOT/target/landing-shots.log
mkdir -p "$ROOT/target"
exec > >(tee "$LOG") 2>&1
echo "shoot.sh $(date)"

command -v cwebp >/dev/null || { echo "cwebp missing: brew install webp"; exit 1; }

# A short path: the demo's sockets live under it, and socket paths are capped.
RUN=$(mktemp -d /tmp/boo-shots.XXXXXX)
D=$RUN/home
PID=

stop_demo() {
  [ -n "$PID" ] && kill "$PID" 2>/dev/null
  PID=
  sleep 1
}

cleanup() {
  stop_demo
  # The demo's boo-server and its shells outlive the GUI. Only they carry
  # this run's temp path on their command line.
  pkill -f "$RUN/" 2>/dev/null
  sleep 1
  rm -rf "$RUN"
}
trap cleanup EXIT

screencapture -x "$RUN/perm.png" 2>/dev/null || {
  echo "This terminal has no Screen Recording permission."
  exit 1
}

echo "building boo-gui and boo..."
(cd "$ROOT" && cargo build -q -p boo-gui -p boo-cli) || exit 1

# The demo home: shell config, the fake agent scripts and the tidepool repo.
cp -R "$HERE/home" "$D"
mkdir -p "$D/.boo" "$D/code/tidepool"
(
  cd "$D/code/tidepool" || exit 1
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  export GIT_COMMITTER_NAME=Demo GIT_COMMITTER_EMAIL=demo@example.com
  git init -q -b main
  git config user.name Demo
  git config user.email demo@example.com
  git am -q --committer-date-is-author-date "$HERE"/tidepool/0*.patch
  git apply "$HERE/tidepool/work.patch"
) || { echo "could not build the demo repo"; exit 1; }
sed "s#@HOME@#$D#g" "$HERE/session.tpl.json" > "$RUN/session.json"

# start <theme>: a fresh demo Boo on the template session.
start() {
  stop_demo
  printf '{"welcomeShown":true,"themeName":"%s"}\n' "$1" > "$D/.boo/settings.json"
  cp "$RUN/session.json" "$D/.boo/session.json"
  (cd "$D" && HOME=$D ZDOTDIR=$D SHELL=/bin/zsh nohup "$ROOT/target/debug/boo-gui" \
    --socket "$D/.boo/boo-demo.sock" --shell /bin/zsh > "$RUN/gui.log" 2>&1 &
    echo $! > "$RUN/pid")
  PID=$(cat "$RUN/pid")
  sleep "$WAIT"
}

# panel <id>: open a sidebar panel beside the bottom-right pane.
panel() {
  env -u BOO_TAB_ID -u BOO_TOKEN BOO_PANE_ID=$P3 BOO_SOCK="$D/.boo/boo-demo.sock" HOME=$D \
    "$ROOT/target/debug/boo" panel "$1" --direction right
  sleep 3
}

# shot <name>: capture the demo's main window, without its shadow.
shot() {
  # A cold debug build can take longer than WAIT to show its window.
  wid=
  tries=0
  while [ -z "$wid" ] && [ "$tries" -lt 30 ]; do
    wid=$(osascript -l JavaScript "$HERE/winid.js" "$PID" | awk '$3=="layer=0"{print $1; exit}')
    [ -n "$wid" ] || { sleep 1; tries=$((tries + 1)); }
  done
  [ -n "$wid" ] || { echo "no demo window after ${WAIT}s + 30s"; cat "$RUN/gui.log"; exit 1; }
  screencapture -x -o -l"$wid" "$RUN/$1.png" || exit 1
  sips -z 1075 1720 "$RUN/$1.png" --out "$RUN/w-$1.png" >/dev/null
  cwebp -quiet -q 86 "$RUN/w-$1.png" -o "$OUT/$1.webp"
  echo "  $1.webp"
}

for t in "dark:Boo Dark" "light:Boo Light"; do
  n=${t%%:*}
  theme=${t#*:}
  echo "$theme"
  start "$theme"; shot "hero-$n"
  start "$theme"; panel agents; shot "agents-$n"
  start "$theme"; panel git; shot "git-$n"
done
