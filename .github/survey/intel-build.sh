#!/bin/bash
# Builds Intel programs on an ARM Mac.
set -x
rustup target add x86_64-apple-darwin || exit 1
P=$(ls target/toolchains/llvm/active/lib/clang/*/lib/darwin/libclang_rt.osx.a)
X=$(xcrun clang -print-resource-dir)/lib/darwin/libclang_rt.osx.a
lipo -info "$P" "$X"
lipo "$X" -thin x86_64 -output /tmp/rt-x86.a || exit 1
lipo -create "$P" /tmp/rt-x86.a -output /tmp/rt-both.a || exit 1
cp -f /tmp/rt-both.a "$P" || exit 1
T=x86_64-apple-darwin; O=build/intel; mkdir -p $O/std $O/bin
rm -rf $O/std
./target/ci/xtask-compiler standard-library build --output $O/std --target $T || exit 1
./target/ci/xtask-compiler runtime-artifact build --output $O/rt --target $T || exit 1
set +x
M=$(find $O/rt -name '*.brayrt' | head -1); echo "runtime $M"
for f in xtask/fixtures/native-execution/standard-hello-world.bray xtask/fixtures/runtime-products/{synchronous,execution}/*.bray; do
  grep -q '@link(name = "bray_' $f && continue
  n=$(basename $f .bray)
  if ./target/ci/brayc --standard-library-root $O/std --product-kind executable --target $T build --runtime-artifact $M --output $O/out/$n $f > $O/log 2>&1; then
    x=$(find $O/out/$n -type f -perm -100 | head -1)
    if [ -n "$x" ]; then cp "$x" $O/bin/$n; [ -f ${f%.bray}.json ] && cp ${f%.bray}.json $O/bin/$n.json; else echo "NO EXECUTABLE $n"; find $O/out/$n | head; fi
  else echo "BUILD FAILED $n"; tail -8 $O/log; fi
  rm -rf $O/out/$n
done
ls $O/bin | grep -vc json
P=standard-library/targets/probes/x86_64_apple_darwin.c
target/toolchains/llvm/active/bin/clang --target=$T -std=c11 -isysroot "$SDKROOT" $P -o $O/bin/os-binding-probe || clang --target=$T -std=c11 $P -o $O/bin/os-binding-probe
file $O/bin/os-binding-probe
exit 0
