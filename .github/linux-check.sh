#!/bin/bash
# Runs Gromko on a computer without a sound card: speech goes into a false microphone, and we record
# what other programs would hear from the microphone "Gromko". Usage: linux-check.sh <gromko> <out>
set -euo pipefail
gromko=$(realpath "$1"); mkdir -p "$2"; out=$(realpath "$2")
if [ -z "${INSIDE:-}" ]; then
  export INSIDE=1 XDG_RUNTIME_DIR=$(mktemp -d) XDG_CONFIG_HOME=$(mktemp -d)
  chmod 700 "$XDG_RUNTIME_DIR"
  exec dbus-run-session -- xvfb-run -a -s '-screen 0 800x700x24' "$0" "$gromko" "$out"
fi
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT

pipewire >"$out/pipewire.log" 2>&1 & sleep 1
wireplumber >"$out/wireplumber.log" 2>&1 &
pipewire-pulse >"$out/pulse.log" 2>&1 & sleep 2
# What goes into "mouth" comes out of the microphone "room". A null sink with the class Audio/Source would
# not do: WirePlumber 0.4 waits for its ports forever and connects nobody.
pw-loopback -c 1 -m '[ MONO ]' --capture-props='media.class=Audio/Sink node.name=mouth' \
  --playback-props='media.class=Audio/Source node.name=room node.description=RoomMic' >"$out/loopback.log" 2>&1 &
pactl load-module module-null-sink sink_name=phones sink_properties=node.description=Phones >/dev/null
sleep 1

espeak-ng -v en -s 130 -w "$out/speech.wav" \
  "Hello, this is a test of the microphone. One, two, three, four, five. How do you hear me now?"
sox "$out/speech.wav" -r 48000 -c 1 -b 16 "$out/in.wav" gain -n -9 pad 1 2

"$gromko" --start >"$out/gromko.log" 2>&1 & program=$!
sleep 10
pw-dump >"$out/nodes.json"
import -window root "$out/window.png" || true

echo "Nodes:"; jq -r '.[] | select(.type == "PipeWire:Interface:Node") | .info.props | "\(."media.class")  \(."node.name")"' "$out/nodes.json"
jq -e '[.[] | select(.info.props."node.name" == "gromko" and .info.props."media.class" == "Audio/Source")] | length == 1' "$out/nodes.json" >/dev/null \
  || { echo "There is no microphone Gromko"; cat "$out/gromko.log"; exit 1; }

length=$(soxi -D "$out/in.wav" | cut -d. -f1)
timeout $((length + 4)) pw-record --target gromko --rate 48000 --channels 1 "$out/out.wav" & sleep 1
pw-play --target mouth "$out/in.wav" & sleep 3
pw-link -l >"$out/links.txt" || true
sleep $((length + 1))

# Too late to look at the links after the recorder is gone.
echo "Links:"; cat "$out/links.txt"
for file in in out; do echo "== $file"; sox "$out/$file.wav" -n stat 2>&1 | grep -E "Length|Maximum amp|RMS.*amp"; done
loud=$(sox "$out/out.wav" -n stat 2>&1 | awk '/RMS.*amplitude/ {print $3}')
awk -v r="$loud" 'BEGIN { exit !(r > 0.01) }' || { echo "Gromko is silent"; cat "$out/gromko.log"; exit 1; }

# The second copy must hand over to the first one and exit.
timeout 10 "$gromko" || { echo "The second copy did not exit"; exit 1; }
kill -0 $program || { echo "Gromko died"; cat "$out/gromko.log"; exit 1; }
echo "Memory: $(ps -o rss= -p $program) KB, processor: $(ps -o %cpu= -p $program)%"
echo "All good"
