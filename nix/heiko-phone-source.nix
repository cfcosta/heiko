{ lib, runCommand }:
let
  root = ../.;
  inherit (lib) fileset;
  cargoFile = ../Cargo.toml;
  workspace = builtins.fromTOML (builtins.readFile cargoFile);
  workspaceDependencies = workspace.workspace.dependencies;
  developmentDirs = [
    "tests"
    "examples"
    "benches"
  ];

  # The workspace has flat crate groups. Keep every manifest for Cargo's
  # locked workspace resolution, including manifests outside the phone graph.
  packagesIn =
    directory:
    builtins.filter (dir: builtins.pathExists (dir + "/Cargo.toml")) (
      map (name: directory + "/${name}") (
        builtins.attrNames (lib.filterAttrs (_: type: type == "directory") (builtins.readDir directory))
      )
    );
  dirs = lib.concatMap packagesIn [
    ../crates
    ../crates/plugins
  ];
  package = dir: {
    key = toString dir;
    inherit dir;
    manifest = builtins.fromTOML (builtins.readFile (dir + "/Cargo.toml"));
  };
  # Preserve all normal/build paths, including optional and target-specific
  # edges. Dev paths only participate in workspace resolution for this build.
  pathPackages =
    base: dep: lib.optional (builtins.isAttrs dep && dep ? path) (package (base + "/${dep.path}"));
  dependencies =
    pkg:
    let
      fromTable = table: [
        (table.dependencies or { })
        (table.build-dependencies or { })
      ];
      one =
        name: dep:
        if builtins.isAttrs dep && dep.workspace or false then
          pathPackages root workspaceDependencies.${name}
        else
          pathPackages pkg.dir dep;
    in
    lib.concatMap (table: lib.concatLists (lib.mapAttrsToList one table)) (
      lib.concatMap fromTable ([ pkg.manifest ] ++ builtins.attrValues (pkg.manifest.target or { }))
    );
  reached = builtins.genericClosure {
    startSet = [
      (package ../crates/heiko-phone)
    ]
    ++ lib.concatMap (patches: lib.concatMap (pathPackages root) (builtins.attrValues patches)) (
      builtins.attrValues (workspace.patch or { })
    );
    operator = dependencies;
  };

  production =
    pkg:
    fileset.difference pkg.dir (
      fileset.unions (
        map (name: fileset.maybeMissing (pkg.dir + "/${name}")) (
          developmentDirs
          ++ lib.optionals (pkg.dir == ../crates/heiko-phone) [
            "android"
            "README.md"
          ]
        )
      )
    );
  inputs = fileset.toSource {
    inherit root;
    fileset = fileset.unions (
      [
        cargoFile
        ../Cargo.lock
        ../LICENSE
        ../THIRD_PARTY_NOTICES.md
        (fileset.fileFilter (file: file.hasExt "luau") ../client/default/src)
        (fileset.maybeMissing (root + "/.cargo/config"))
        (fileset.maybeMissing (root + "/.cargo/config.toml"))
      ]
      ++ map (dir: dir + "/Cargo.toml") dirs
      ++ map production reached
    );
  };

  # Cargo discovers conventional target paths even in crates it never
  # compiles. Recreate those paths from filenames without copying bodies.
  conventional =
    dir: base:
    let
      path = dir + "/${base}";
      list = if builtins.pathExists path then builtins.readDir path else { };
    in
    lib.concatLists (
      lib.mapAttrsToList (
        name: type:
        if type == "directory" then
          lib.optional (builtins.pathExists (path + "/${name}/main.rs")) "${base}/${name}/main.rs"
        else
          lib.optional (type == "regular" && lib.hasSuffix ".rs" name) "${base}/${name}"
      ) list
    );
  discovery =
    pkg:
    let
      manifest = pkg.manifest;
      build = manifest.package.build or null;
      targetPath = target: lib.optional (target ? path) target.path;
      explicit = lib.concatMap (kind: lib.concatMap targetPath (manifest.${kind} or [ ])) [
        "bin"
        "test"
        "example"
        "bench"
      ];
      relative = lib.removePrefix (toString root + "/") (toString pkg.dir);
    in
    map (path: "${relative}/${path}") (
      builtins.filter (path: builtins.pathExists (pkg.dir + "/${path}")) (
        [
          "build.rs"
          "src/lib.rs"
          "src/main.rs"
        ]
        ++ lib.optional (builtins.isString build) build
        ++ targetPath (manifest.lib or { })
        ++ explicit
        ++ lib.concatMap (conventional pkg.dir) ([ "src/bin" ] ++ developmentDirs)
      )
    );
  stubs = lib.unique (lib.concatMap (dir: discovery (package dir)) dirs);
in
runCommand "heiko-phone-source" { } ''
  mkdir -p "$out"
  cp -r ${inputs}/. "$out/"
  chmod -R u+w "$out"
  for target in ${lib.escapeShellArgs stubs}; do
    if [ ! -e "$out/$target" ]; then
      mkdir -p "$out/$(dirname "$target")"
      printf '%s\n' 'compile_error!("Android source staging only retained this target for Cargo discovery");' > "$out/$target"
    fi
  done
''
