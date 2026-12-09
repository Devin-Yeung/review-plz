{
  perSystem =
    {
      pkgs,
      config,
      rustToolchain,
      ...
    }:
    {
      devShells.default = pkgs.mkShell {
        packages = with pkgs; [
          rustToolchain
          jujutsu
          jjui
          config.treefmt.build.wrapper
        ];
      };
    };
}
