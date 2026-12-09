{
  perSystem =
    {
      pkgs,
      config,
      rustToolchain,
      ...
    }:
    let
      rustPlatform = pkgs.makeRustPlatform {
        cargo = rustToolchain;
        rustc = rustToolchain;
      };
    in
    {
      packages.review-plz = rustPlatform.buildRustPackage {
        pname = "review-plz";
        version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).package.version;
        src = pkgs.lib.cleanSource ../.;
        cargoLock.lockFile = ../Cargo.lock;
        meta.mainProgram = "review-plz";
      };

      packages.default = config.packages.review-plz;
      checks.review-plz = config.packages.review-plz;

      apps.default = {
        type = "app";
        program = pkgs.lib.getExe config.packages.review-plz;
      };
    };
}
