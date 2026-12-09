#!/usr/bin/env bash
#
# Live file search — the flagship example of a *script* live source.
#
# The file roster is built ONCE in this process and filtered in-process on
# every keystroke, so aerofi's RSS stays flat: the dataset never enters the
# launcher — only small, already-filtered frames cross the pipe.
#
#   @aerofi.mode rofi   -> interactive two-way session (stays open)
#   @aerofi.prefix f    -> type "f " in the main box to route straight here
#   live-search below   -> aerofi sends \0change on each keystroke
#
# On select, the chosen path is revealed in Finder.

# @aerofi.schemaVersion 1
# @aerofi.title File Search
# @aerofi.mode rofi
# @aerofi.packageName Examples
# @aerofi.icon 🗂️
# @aerofi.prefix f
# @aerofi.show_search true
# @aerofi.description Live file search — roster held in this process

set -euo pipefail
# Case-insensitive matching for the roster filter (bash 3.2-compatible;
# avoids bash-4-only ${var,,}). Also makes the event `case` patterns
# case-insensitive, which is harmless — the protocol keys are lowercase.
shopt -s nocasematch

US=$'\x1f'
MAX_ROWS=200     # cap rows per emitted frame
MAX_ROSTER=2000  # cap the in-process roster (memory discipline / snappy)

# Roots to index. Override with AEROFI_FS_ROOTS (space-separated, no spaces
# within a path). Defaults to the usual user folders that exist.
default_roots=("$HOME/Desktop" "$HOME/Downloads" "$HOME/Documents")
if [ -n "${AEROFI_FS_ROOTS:-}" ]; then
  read -r -a roots <<<"$AEROFI_FS_ROOTS"
else
  roots=()
  for r in "${default_roots[@]}"; do
    [ -d "$r" ] && roots+=("$r")
  done
fi
[ "${#roots[@]}" -eq 0 ] && roots=("$HOME")

# --- build the roster once --------------------------------------------------
roster=()
while IFS= read -r -d '' f; do
  roster+=("$f")
  [ "${#roster[@]}" -ge "$MAX_ROSTER" ] && break
done < <(find "${roots[@]}" -maxdepth 6 -type f -not -path '*/.*' -print0 2>/dev/null)

# The prefix router passes the post-prefix query as $1 (may be empty).
initial_query="${1:-}"

# --- emit one frame ---------------------------------------------------------
# $1 = prompt label; remaining args = row strings.
emit() {
  local label="$1"
  shift
  printf '\0prompt\x1f%s\n' "$label"
  if [ "$#" -eq 0 ]; then
    printf 'no match\0id\x1f__none__\0nonselectable\x1ftrue\n'
  fi
  local i=0
  local row
  for row in "$@"; do
    printf '%b\n' "$row"
    i=$((i + 1))
    [ "$i" -ge "$MAX_ROWS" ] && break
  done
  printf '\0flush\n'
}

# Build rows matching a query (empty = all) into the global `rows`.
build_rows() {
  local q="$1" f base
  rows=()
  for f in "${roster[@]}"; do
    base="${f##*/}"
    if [ -z "$q" ] || [[ "$f" == *"$q"* ]]; then
      rows+=("${base}\0id\x1f${f}\0icon\x1f📄\0meta\x1f${f}")
      [ "${#rows[@]}" -ge "$MAX_ROWS" ] && break
    fi
  done
}

# --- first frame (honors the initial query passed by the prefix router) ------
printf '\0live-search\x1ftrue\n'
build_rows "$initial_query"
emit "File search (${#roster[@]})" ${rows[@]+"${rows[@]}"}

# --- live-search event loop --------------------------------------------------
while :; do
  IFS= read -r -n 1 _nul       # aerofi prefixes each event line with a NUL
  IFS= read -r line || break   # then the rest of the line

  case "$line" in
    change*)
      # "change\x1f<query>" — re-filter the roster in-process and re-emit.
      q="${line#*"$US"}"
      build_rows "$q"
      emit "File search" ${rows[@]+"${rows[@]}"}
      ;;
    event*select*)
      IFS="$US" read -r -a fields <<<"$line"
      path=""
      for p in "${fields[@]}"; do
        case "$p" in
          id:*) path="${p#id:}" ;;
        esac
      done
      [ -n "$path" ] && [ -e "$path" ] && open -R "$path" 2>/dev/null
      exit 0
      ;;
  esac
done
