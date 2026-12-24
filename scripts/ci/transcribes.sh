#!/usr/bin/env bash
# Let a Mac build of wrat write down a spoken sentence, with the smallest
# Whisper model: whisper.cpp was built right, and Metal does its part.
#
#   scripts/ci/transcribes.sh <the binary>
set -euo pipefail
wrat=${1:?the binary}

home=$(mktemp -d)
export HOME="$home" WRAT_NO_UPDATE_CHECK=1
# The Intel build runs in Rosetta here, which has AVX and says so when asked.
export ROSETTA_ADVERTISE_AVX=1
models="$home/Library/Application Support/wrat/models"
mkdir -p "$models"

# The file and its checksum are the ones in crates/core/src/engine/library.rs.
model="$models/ggml-tiny.en-q5_1.bin"
curl -fsSL --retry 3 -o "$model" \
  https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.en-q5_1.bin
echo "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b  $model" | shasum -a 256 -c - >/dev/null

say -o "$home/said.aiff" "The second stove is in the kitchen."
afconvert -f WAVE -d LEI16@16000 -c 1 "$home/said.aiff" "$home/said.wav"
"$wrat" "$home/said.wav" --txt --out "$home/said.txt" --engine whispercpp --model tiny.en-q5_1
cat "$home/said.txt"
grep -qi "stove.*kitchen" "$home/said.txt"
