# The phone app (docs/decisions/0013-phones-connect-to-a-running-heiko.md),
# built without cargo-ndk or a networked Gradle:
#
# - `lib`: heiko-phone cross-compiled for arm64 Android (API 31) with the
#   NDK's clang, as `lib/arm64-v8a/libheiko_phone.so`, next to the NDK's
#   `libc++_shared.so` used by the Luau client runtime.
# - `apk`: the Gradle project, offline, with those libraries as its
#   jniLibs and the optional desktop client archive as an asset, signed with
#   the debug key committed beside it.
#
# Gradle's dependencies come from `crates/heiko-phone/android/deps.json`,
# recorded by `scripts/update-android-deps.sh`; run it after changing a
# dependency or a plugin version in the Gradle files.
{
  lib,
  stdenvNoCC,
  writeShellApplication,
  gradle_9,
  unzip,
  clientBundle,
  jdk21,
  androidRust,
  androidSdk,
  ghosttyVendor,
  cargoLock,
  makeRustPlatform,
}:

let
  sdk = "${androidSdk}/libexec/android-sdk";
  ndkVersion = "29.0.14206865";
  ndk = "${sdk}/ndk/${ndkVersion}";
  ndkBin = "${ndk}/toolchains/llvm/prebuilt/linux-x86_64/bin";
  # minSdk in app/build.gradle.kts.
  api = "31";
  target = "aarch64-linux-android";
  abi = "arm64-v8a";

  rustPlatform = makeRustPlatform {
    cargo = androidRust;
    rustc = androidRust // {
      targetPlatforms = lib.platforms.all;
      badTargetPlatforms = [ ];
    };
  };

  lib' = rustPlatform.buildRustPackage {
    pname = "heiko-phone-lib";
    version = "0.1.0";

    # The Rust sources only: the Gradle project, and whatever Gradle left
    # in it, stays out.
    src = lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.difference (lib.fileset.unions [
        ../Cargo.toml
        ../Cargo.lock
        ../crates
      ]) ../crates/heiko-phone/android;
    };

    inherit cargoLock;

    nativeBuildInputs = [ ghosttyVendor.zig ];

    # The sqlx query metadata is committed; no database at build time.
    SQLX_OFFLINE = "true";
    inherit (ghosttyVendor) GHOSTTY_SOURCE_DIR GHOSTTY_ZIG_SYSTEM_DIR;

    # What cargo-ndk sets: the NDK's clang for the target's C and C++
    # (cc-rs reads the target's own variables before CC and CXX, so the
    # host's compiler still builds the build scripts) and as the linker.
    CARGO_BUILD_TARGET = target;
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = "${ndkBin}/${target}${api}-clang";
    CC_aarch64_linux_android = "${ndkBin}/${target}${api}-clang";
    CXX_aarch64_linux_android = "${ndkBin}/${target}${api}-clang++";
    AR_aarch64_linux_android = "${ndkBin}/llvm-ar";
    ANDROID_NDK_HOME = ndk;
    ANDROID_NDK_ROOT = ndk;

    # buildRustPackage builds for the host; this is a cross build.
    buildPhase = ''
      runHook preBuild
      export HOME="$TMPDIR"
      # Panic locations in the standard library's generic code name its
      # sources in the toolchain's store path, which would drag the
      # toolchain into the library's closure, and the APK's.
      rustSrc="$(realpath "$(rustc --print sysroot)/lib/rustlib/src/rust")"
      export RUSTFLAGS="''${RUSTFLAGS:-} --remap-path-prefix=$rustSrc=/rustc/src"
      cargo build --frozen --release --package heiko-phone --target ${target}
      runHook postBuild
    '';

    doCheck = false;

    installPhase = ''
      runHook preInstall
      mkdir -p $out/lib/${abi}
      ${ndkBin}/llvm-strip --strip-unneeded \
        -o $out/lib/${abi}/libheiko_phone.so \
        target/${target}/release/libheiko_phone.so
      cp ${ndk}/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/${target}/libc++_shared.so \
        $out/lib/${abi}/
      runHook postInstall
    '';

    # Android libraries: the host's strip and patchelf have no business
    # with them.
    dontFixup = true;

    meta = {
      description = "heiko-phone's native library for arm64 Android";
      homepage = "https://github.com/cfcosta/heiko";
      license = lib.licenses.mit;
      platforms = [ "x86_64-linux" ];
    };
  };

  # The APK, with `jniLibs` as its native libraries, or with none, which
  # is enough for recording Gradle's dependencies without building Rust.
  mkApk =
    jniLibs:
    stdenvNoCC.mkDerivation {
      pname = "heiko-phone-apk";
      version = "0.1.0";

      src = lib.fileset.toSource {
        root = ../crates/heiko-phone/android;
        fileset = lib.fileset.unions [
          ../crates/heiko-phone/android/build.gradle.kts
          ../crates/heiko-phone/android/settings.gradle.kts
          ../crates/heiko-phone/android/gradle.properties
          ../crates/heiko-phone/android/debug.keystore
          ../crates/heiko-phone/android/app/build.gradle.kts
          ../crates/heiko-phone/android/app/src/main/AndroidManifest.xml
          ../crates/heiko-phone/android/app/src/main/java
          ../crates/heiko-phone/android/app/src/main/res
        ];
      };

      nativeBuildInputs = [
        gradle_9
        jdk21
        unzip
      ];

      mitmCache = gradle_9.fetchDeps {
        pkg = mkApk null;
        data = ../crates/heiko-phone/android/deps.json;
      };

      ANDROID_HOME = sdk;
      ANDROID_SDK_ROOT = sdk;
      JAVA_HOME = jdk21.home;

      gradleFlags = [
        "-Dorg.gradle.java.home=${jdk21.home}"
        # Gradle's own aapt2 comes from Maven, linked against a
        # filesystem Nix does not have; the SDK's is patched for it.
        "-Pandroid.aapt2FromMavenOverride=${sdk}/build-tools/36.0.0/aapt2"
      ];
      gradleBuildTask = "assembleDebug";
      # Recording runs the build itself: the default, resolving every
      # configuration, trips over the Android plugin's ambiguous ones,
      # and would miss what the plugin fetches while it builds.
      gradleUpdateTask = "assembleDebug";

      preBuild = ''
        export ANDROID_USER_HOME="$TMPDIR/android-user-home"
        mkdir -p app/src/main/assets/licenses
        install -Dm444 ${../LICENSE} app/src/main/assets/licenses/LICENSE
        install -Dm444 ${../THIRD_PARTY_NOTICES.md} app/src/main/assets/licenses/THIRD_PARTY_NOTICES.md
        install -Dm444 ${../crates/heiko-ui-kit-rune/assets/fonts/OFL-InstrumentSans.txt} app/src/main/assets/licenses/OFL-InstrumentSans.txt
        install -Dm444 ${../crates/heiko-ui-kit-rune/assets/fonts/OFL-JetBrainsMono.txt} app/src/main/assets/licenses/OFL-JetBrainsMono.txt
      ''
      + lib.optionalString (jniLibs != null) ''
        mkdir -p app/src/main/jniLibs
        cp -r ${jniLibs}/lib/. app/src/main/jniLibs/
        chmod -R u+w app/src/main/jniLibs
        install -Dm444 ${clientBundle}/default.bundle app/src/main/assets/client/default.bundle
        install -Dm444 ${clientBundle}/default.sha256 app/src/main/assets/client/default.sha256
      '';

      installPhase = ''
        runHook preInstall
        apk=app/build/outputs/apk/debug/app-debug.apk
        test -s "$apk"
      ''
      + lib.optionalString (jniLibs != null) ''
        for file in default.bundle default.sha256; do
          unzip -p "$apk" "assets/client/$file" > "$TMPDIR/$file"
          cmp "$TMPDIR/$file" "${clientBundle}/$file"
        done
        for file in libheiko_phone.so libc++_shared.so; do
          unzip -p "$apk" "lib/${abi}/$file" > "$TMPDIR/$file"
          test -s "$TMPDIR/$file"
          cmp "$TMPDIR/$file" "${jniLibs}/lib/${abi}/$file"
        done
        wc -c "$apk" "$TMPDIR/libheiko_phone.so"
      ''
      + ''
        install -Dm444 "$apk" $out/heiko-phone-debug.apk
        install -Dm444 ${../LICENSE} $out/share/licenses/heiko-phone/LICENSE
        install -Dm444 ${../THIRD_PARTY_NOTICES.md} $out/share/licenses/heiko-phone/THIRD_PARTY_NOTICES.md
        install -Dm444 ${../crates/heiko-ui-kit-rune/assets/fonts/OFL-InstrumentSans.txt} $out/share/licenses/heiko-phone/OFL-InstrumentSans.txt
        install -Dm444 ${../crates/heiko-ui-kit-rune/assets/fonts/OFL-JetBrainsMono.txt} $out/share/licenses/heiko-phone/OFL-JetBrainsMono.txt
        runHook postInstall
      '';

      dontFixup = true;

      meta = {
        description = "heiko on an Android phone, as a debug preview APK";
        homepage = "https://github.com/cfcosta/heiko";
        license = lib.licenses.mit;
        platforms = [ "x86_64-linux" ];
        sourceProvenance = with lib.sourceTypes; [
          fromSource
          binaryBytecode # Gradle's dependencies
          binaryNativeCode # the Android SDK's tools
        ];
      };
    };

  apk = mkApk lib';
in
{
  lib = lib';
  inherit apk;

  # `nix run .#heiko-phone-install`: installs the APK on the phone adb
  # sees, over the last one.
  install = writeShellApplication {
    name = "heiko-phone-install";
    text = ''
      exec ${sdk}/platform-tools/adb install -r "$@" ${apk}/heiko-phone-debug.apk
    '';
  };

  # Rewrites deps.json; run from the repository's root.
  updateDeps = apk.mitmCache.updateScript;
}
