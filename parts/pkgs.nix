{ inputs, ... }:

{
  perSystem =
    { system, pkgs, ... }:
    {
      _module.args.pkgs = import inputs.nixpkgs {
        inherit system;
        overlays = [ inputs.rust-overlay.overlays.default ];
      };
      _module.args.rustToolchain = pkgs.rust-bin.fromRustupToolchainFile ../rust-toolchain.toml;
    };
}
