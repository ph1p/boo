st() { # state app title msg [kind]
  local t m k=""; t=$(printf '%s' "$3" | base64); m=$(printf '%s' "$4" | base64)
  [ -n "$5" ] && k=":kind=$5"
  printf '\033]7501;state=%s:app=%s:title=%s:msg=%s%s\033\\' "$1" "$2" "$t" "$m" "$k"
}
title() { printf '\033]0;%s\007' "$1"; }
B=$'\033[1m'; D=$'\033[2m'; R=$'\033[0m'; G=$'\033[32m'; Y=$'\033[33m'; C=$'\033[36m'; M=$'\033[35m'; RD=$'\033[31m'
hold() { stty -echo 2>/dev/null; while :; do sleep 3600; done; }
