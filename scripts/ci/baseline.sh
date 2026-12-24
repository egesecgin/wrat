#!/usr/bin/env bash
# Which processors a build of wrat runs on, and which macOS.
#
#   baseline.sh flags <target>          the settings for the build, one a line
#   baseline.sh check <target> <dir>    look through what was built in a target
#                                       directory for instructions beyond them
#
# For a Mac, MACOSX_DEPLOYMENT_TARGET is the oldest macOS, for both.
#
# whisper.cpp builds for the processor it is built on unless told not to. A
# build made on a newer one than yours stops with an illegal instruction.
# Give the flags to every build that leaves this machine, before cargo runs:
# cargo does not build whisper.cpp again when they change.
set -euo pipefail

what=${1:?flags or check}
target=${2:?a target, such as x86_64-unknown-linux-gnu}

case $target in
  # AVX2, FMA, F16C and BMI2: Intel since 2013, AMD since 2015.
  x86_64-*-linux-* | x86_64-*-windows-*)
    flags="GGML_SSE42=ON GGML_AVX=ON GGML_F16C=ON GGML_FMA=ON GGML_BMI2=ON GGML_AVX2=ON GGML_AVX512=OFF"
    beyond='zmm|[xy]mm(1[6-9]|2[0-9]|3[01])|%?\bk[1-7]\b|\btmm[0-7]|\{vex\}|vpdp'
    ;;
  # The Mac Pro of 2013 runs macOS 12 and has AVX and F16C but none of the
  # rest. Every other Intel Mac that does has AVX2.
  x86_64-apple-darwin)
    flags="GGML_SSE42=ON GGML_AVX=ON GGML_F16C=ON GGML_FMA=OFF GGML_BMI2=OFF GGML_AVX2=OFF GGML_AVX512=OFF"
    beyond='zmm|[xy]mm(1[6-9]|2[0-9]|3[01])|vpdp|\bvfn?m(add|sub)|\bvp(add|sub|mul|madd|sh|cmp|and|or|xor|unpck|ack|abs|min|max|sign)[a-z0-9]*\b.*ymm|\bvperm(d|q|ps|pd)\b|vbroadcasti128|v(extract|insert|perm2)i128|\b(shlx|shrx|sarx|mulx|rorx|pdep|pext|bzhi|andn)[lq]?\b'
    ;;
  # The first M1.
  aarch64-apple-darwin)
    flags="GGML_CPU_ARM_ARCH=armv8.2-a+dotprod+fp16"
    beyond='\b([su]mmla|usdot|sudot|bfdot|bfmmla|smstart|whilel[ot]|ptrue)\b'
    ;;
  # Anything with 64 bits, a Raspberry Pi 3 too.
  aarch64-*-linux-*)
    flags="GGML_CPU_ARM_ARCH=armv8-a"
    beyond='\b([su]mmla|[su]dot|usdot|sudot|bfdot|bfmmla|smstart|whilel[ot]|ptrue)\b|\bv[0-9]+\.8h.*\bfmla\b|\bfmla\b.*\.8h'
    ;;
  *)
    echo "baseline: no processor chosen for $target" >&2
    exit 1
    ;;
esac

case $target in
  *-apple-darwin)
    oldest=${MACOSX_DEPLOYMENT_TARGET:?the oldest macOS, such as 11.0}
    ;;
  *) oldest= ;;
esac

if [ "$what" = flags ]; then
  printf '%s\n' GGML_NATIVE=OFF $flags
  [ -n "$oldest" ] || exit 0
  # ggml asks Accelerate for a cblas_sgemm that came with macOS 13.3. This
  # leaves it with the one every macOS has.
  echo "CXXFLAGS_${target//-/_}=-UACCELERATE_NEW_LAPACK"
  # ggml looks at the macOS version as it runs. The function for that is in
  # clang's own library, which Rust does not link.
  runtime=$(clang --print-resource-dir)/lib/darwin/libclang_rt.osx.a
  [ -f "$runtime" ] || { echo "baseline: no $runtime" >&2; exit 1; }
  # Recording the system's audio takes functions from macOS 14.2. With fixup
  # chains, the linker's choice from 12.0 on, an older macOS looks for them at
  # the start and does not start wrat.
  link="-Clink-arg=-Wl,-no_fixup_chains,$runtime"
  # Cargo reads this one and then no RUSTFLAGS, so those go in as well. It is
  # split at \x1f: the path may have spaces.
  before=${CARGO_ENCODED_RUSTFLAGS:-}
  if [ -z "$before" ] && [ -n "${RUSTFLAGS:-}" ]; then
    before=$(echo $RUSTFLAGS | tr ' ' '\037')
  fi
  printf 'CARGO_ENCODED_RUSTFLAGS=%s\n' "${before:+$before$'\x1f'}$link"
  exit
fi

dir=${3:?the target directory}
# Rust's own (the llvm-tools component) reads every system's files.
objdump=$(find "$(rustc --print sysroot)" -name 'llvm-objdump*' -type f | head -1)
[ -n "$objdump" ] || objdump=$(command -v llvm-objdump || command -v objdump) || {
  echo "baseline: no objdump" >&2
  exit 1
}

# The libraries, not wrat itself: other code in there may look at the
# processor first and then use what it finds.
libs=$(find "$dir" -path '*whisper-rs-sys*' \( -name '*ggml*.a' -o -name '*ggml*.lib' -o -name 'whisper.lib' -o -name 'libwhisper.a' \) -path '*/out/lib*/*')
[ -n "$libs" ] || { echo "baseline: whisper.cpp was not built in $dir" >&2; exit 1; }
bad=0
seen=0
while IFS= read -r lib; do
  out=$(mktemp)
  # Without the names of functions: some have "zmm" in them.
  "$objdump" -d "$lib" | sed 's/<.*//' > "$out"
  lines=$(wc -l < "$out")
  seen=$((seen + lines))
  found=$(grep -Eci "$beyond" "$out" || true)
  echo "$lib: $((lines)) lines, $found beyond the baseline"
  if [ "$found" -gt 0 ]; then
    grep -Ei "$beyond" "$out" | head -5
    bad=1
  fi
  if [ -n "$oldest" ]; then
    # What an object built for a newer macOS finds there it uses without
    # looking at the version.
    otool -l "$lib" | awk -v oldest="$oldest" '
      function number(v, p) { split(v, p, "."); return p[1] * 10000 + p[2] * 100 + p[3] }
      /^[^ ].*\):$/ { object = $0; sub(/.*\(/, "", object); sub(/\):$/, "", object) }
      $1 == "cmd" { cmd = $2 }
      (cmd == "LC_BUILD_VERSION" && $1 == "minos") || (cmd == "LC_VERSION_MIN_MACOSX" && $1 == "version") {
        read++
        if (number($2) > number(oldest)) { print "  " object " is for macOS " $2; newer++ }
      }
      END {
        print "  " read + 0 " objects, " newer + 0 " for a macOS after " oldest
        exit !read || newer
      }' > "$out" || bad=1
    cat "$out"
  fi
  rm -f "$out"
done <<< "$libs"
[ "$seen" -gt 100000 ] || { echo "baseline: that is too little code to have been read" >&2; exit 1; }
exit $bad
