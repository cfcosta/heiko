{
  runCommand,
  makeBinaryWrapper,
  librsvg,
  libicns,
  git,
  heikoBin,
  pluginBundle,
  clientBundle,
  icon,
}:

runCommand "heiko-app-${heikoBin.version}"
  {
    nativeBuildInputs = [
      makeBinaryWrapper
      librsvg
      libicns
    ];
  }
  ''
    bundle="$out/Heiko.app/Contents"
    mkdir -p "$bundle/MacOS" "$bundle/Resources"

    cat > "$bundle/Info.plist" <<'PLIST'
    <?xml version="1.0" encoding="UTF-8"?>
    <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
    <plist version="1.0">
    <dict>
      <key>CFBundleExecutable</key>
      <string>heiko</string>
      <key>CFBundleIdentifier</key>
      <string>dev.cfcosta.heiko</string>
      <key>CFBundleName</key>
      <string>Heiko</string>
      <key>CFBundlePackageType</key>
      <string>APPL</string>
      <key>CFBundleShortVersionString</key>
      <string>${heikoBin.version}</string>
      <key>CFBundleVersion</key>
      <string>${heikoBin.version}</string>
      <key>CFBundleIconFile</key>
      <string>Heiko.icns</string>
      <key>NSHighResolutionCapable</key>
      <true/>
    </dict>
    </plist>
    PLIST

    for size in 16 32 48 128 256 512; do
      rsvg-convert -w "$size" -h "$size" "${icon}" -o "heiko-$size.png"
    done
    png2icns "$bundle/Resources/Heiko.icns" heiko-*.png
    ln -s "${pluginBundle}" "$bundle/Resources/plugins"
    ln -s "${clientBundle}" "$bundle/Resources/client"

    # Keep the Rust executable in the bundle so AppKit sees its metadata.
    install -m755 "${heikoBin}/libexec/heiko" "$bundle/MacOS/heiko"
    wrapProgram "$bundle/MacOS/heiko" \
      --prefix PATH : "${git}/bin" \
      --set-default HEIKO_PLUGINS_DIR "$bundle/Resources/plugins" \
      --set-default HEIKO_CLIENT_BUNDLE "$bundle/Resources/client/default.bundle"

    test -s "$bundle/Resources/Heiko.icns"
    test -f "$bundle/Resources/plugins/built-in.toml"
    env -u HEIKO_PLUGINS_DIR "$bundle/MacOS/heiko" --version
  ''
