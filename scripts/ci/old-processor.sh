#!/usr/bin/env bash
# Run a Linux x86_64 wrat on an emulated processor from before AVX: it starts,
# says why whisper.cpp cannot run, and gets as far as asking a cloud engine.
set -euo pipefail
wrat=${1:?the binary}

home=$(mktemp -d)
export HOME="$home" WRAT_NO_UPDATE_CHECK=1
unset OPENAI_API_KEY
old() { qemu-x86_64 -cpu Nehalem "$wrat" "$@"; }

old --version

ffmpeg -loglevel error -f lavfi -i "sine=frequency=300:duration=2" -ar 16000 -ac 1 "$home/tone.wav"
expect() {
  local engine=$1 words=$2 code=0 said
  said=$(old "$home/tone.wav" --txt --engine "$engine" 2>&1) || code=$?
  echo "$engine: exit $code: $said"
  # 132 is an illegal instruction.
  [ "$code" = 1 ] && grep -q "$words" <<< "$said"
}
expect whispercpp "needs a processor with AVX"
expect openai "API key"
