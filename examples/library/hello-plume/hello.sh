#!/bin/sh
# Demo game: increments a counter stored in the save directory.
set -eu
SAVE_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/hello-plume"
SAVE_FILE="$SAVE_DIR/counter.txt"
mkdir -p "$SAVE_DIR"
COUNT=0
[ -f "$SAVE_FILE" ] && COUNT=$(cat "$SAVE_FILE")
COUNT=$((COUNT + 1))
echo "$COUNT" > "$SAVE_FILE"
echo "Hello from Plume! You have launched this game $COUNT time(s)."
echo "Save file: $SAVE_FILE"
