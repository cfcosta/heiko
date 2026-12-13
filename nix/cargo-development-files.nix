# The part of a crate's development directories that is not needed to
# discover Cargo targets. Retain ambiguous roots so Cargo can report them.
{ lib }:
let
  inherit (lib) fileset;
  groups = {
    test = {
      directory = "tests";
      auto = "autotests";
    };
    bench = {
      directory = "benches";
      auto = "autobenches";
    };
    example = {
      directory = "examples";
      auto = "autoexamples";
    };
  };
  targetsIn =
    directory:
    lib.mapAttrsToList (
      name: type:
      if type == "directory" then
        directory + "/${name}/main.rs"
      else if type == "regular" && lib.hasSuffix ".rs" name then
        directory + "/${name}"
      else
        null
    ) (if builtins.pathExists directory then builtins.readDir directory else { });
in
crate:
let
  descriptor = crate + "/Cargo.toml";
  manifest =
    if builtins.pathExists descriptor then builtins.fromTOML (builtins.readFile descriptor) else { };
  package = manifest.package or { };
  selectedRoots = lib.concatLists (
    lib.mapAttrsToList (
      kind: group:
      let
        directory = crate + "/${group.directory}";
        explicit = manifest.${kind} or [ ];
      in
      if package.${group.auto} or true then
        builtins.filter (path: path != null) (targetsIn directory)
      else
        lib.concatMap (
          target:
          lib.optionals (!(target ? path) && target ? name) [
            (directory + "/${target.name}.rs")
            (directory + "/${target.name}/main.rs")
          ]
        ) explicit
    ) groups
  );
  explicitRoots =
    let
      build = package.build or null;
      custom = target: lib.optional (target ? path) (crate + "/${target.path}");
    in
    lib.optional (builtins.isString build) (crate + "/${build}")
    ++ custom (manifest.lib or { })
    ++ lib.concatMap (kind: lib.concatMap custom (manifest.${kind} or [ ])) [
      "bin"
      "test"
      "bench"
      "example"
    ];
  development = fileset.unions (
    map (group: fileset.maybeMissing (crate + "/${group.directory}")) (builtins.attrValues groups)
  );
in
fileset.difference development (
  fileset.unions (map fileset.maybeMissing (selectedRoots ++ explicitRoots))
)
