#!/usr/bin/env bash
# Build one release APK from the staged JNI libraries, then sign and verify it.
set -euo pipefail
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
: "${version:?Missing workspace version}"
grep -Fq "versionName = \"$version\"" android/app/build.gradle.kts
abi="${SINGLE_ABI:-arm64-v8a}"
case "$abi" in
  arm64-v8a|armeabi-v7a|x86_64) ;;
  *) echo "Unknown ABI" >&2; exit 1 ;;
esac
abis=("$abi")
if [[ "${MULTI_ABI:-false}" == true ]]; then
  abi=universal
  abis=(arm64-v8a armeabi-v7a x86_64)
fi
tools=$(find "$ANDROID_HOME/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)
test -x "$tools/apksigner"
mkdir -p dist
work=$(mktemp -d)
chmod 700 "$work"
trap 'rm -f "$work/signing.jks" "$work/testkey.pk8"' EXIT
if [[ -n "${ANDROID_KEYSTORE_BASE64:-}" ]]; then
  : "${ANDROID_KEY_ALIAS:?Missing signing alias}" "${ANDROID_STORE_PASSWORD:?Missing keystore password}" "${ANDROID_KEY_PASSWORD:?Missing key password}"
  printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 --decode > "$work/signing.jks"
  signer=(--ks "$work/signing.jks" --ks-key-alias "$ANDROID_KEY_ALIAS" --ks-pass env:ANDROID_STORE_PASSWORD --key-pass env:ANDROID_KEY_PASSWORD)
  test_signature=false
else
  if [[ -n "${ANDROID_KEY_ALIAS:-}${ANDROID_STORE_PASSWORD:-}${ANDROID_KEY_PASSWORD:-}" ]]; then
    echo "Incomplete release signing configuration" >&2
    exit 1
  fi
  # AOSP's deliberately PUBLIC test identity is for development only.
  echo "::warning::Using the public AOSP test signature and isolated package org.sgmy.aegisub.test"
  source_url=https://android.googlesource.com/platform/build/+/refs/tags/android-15.0.0_r1/target/product/security
  for ext in pk8 x509.pem; do
    curl -fsSL --retry 4 "$source_url/testkey.$ext?format=TEXT" | base64 --decode > "$work/testkey.$ext"
  done
  (cd "$work" && sha256sum --check <<'CHECKSUMS'
495675d32e89a149d5abe191f4e9c0e218b9068714e9b53a7c91e164a0741a23  testkey.pk8
a4384ba815b9499a5ce349b4e33c1755278873fe2eac150a068823f526e6dbde  testkey.x509.pem
CHECKSUMS
  )
  signer=(--key "$work/testkey.pk8" --cert "$work/testkey.x509.pem")
  test_signature=true
fi
unset ANDROID_KEYSTORE_BASE64
env -u ANDROID_KEY_ALIAS -u ANDROID_STORE_PASSWORD -u ANDROID_KEY_PASSWORD \
  gradle -p android :app:assembleRelease -PtestSignature="$test_signature" --no-daemon --stacktrace
unsigned=android/app/build/outputs/apk/release/app-release-unsigned.apk
apk="dist/Aegisub-Rust-$version-android-$abi.apk"
"$tools/zipalign" -P 16 -f 4 "$unsigned" "$work/aligned.apk"
"$tools/apksigner" sign "${signer[@]}" --out "$apk" "$work/aligned.apk"
"$tools/apksigner" verify --verbose "$apk"
"$tools/zipalign" -c -P 16 4 "$apk"
unzip -Z1 "$apk" > "$work/contents"
for target in "${abis[@]}"; do
  grep -Fx "lib/$target/libaegisub_app.so" "$work/contents"
done
grep -Fx 'assets/fonts/NotoSansCJKsc-Regular.otf' "$work/contents"
grep -Fx 'assets/fonts/OFL.txt' "$work/contents"
"$tools/aapt" dump badging "$apk" > "$work/badging"
grep -E '^(package:|launchable-activity:|native-code:)' "$work/badging"
if [[ "$test_signature" == true ]]; then
  grep -Fq "package: name='org.sgmy.aegisub.test'" "$work/badging"
else
  grep -Fq "package: name='org.sgmy.aegisub'" "$work/badging"
fi
