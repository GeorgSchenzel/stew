{
  description = "stew — stews of repo clones in a box";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      # hc's release builds (nix/herdr-core.nix)
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAll (pkgs: rec {
        # the hub's daemon and the CLI, on the host and in boxes (a bento tool)
        stew = pkgs.callPackage ./nix/package.nix { };
        default = stew;
        # the agent runtime (the hub's core, `stew-hc.service`, and every box's)
        herdr-core = pkgs.callPackage ./nix/herdr-core.nix { };
      });

      # `services.stew` (nix/home-manager.nix): the hub (systemd units on linux; on darwin
      # the packages, launchd agents to come)
      homeManagerModules.stew = import ./nix/home-manager.nix self systems;
      homeManagerModules.default = self.homeManagerModules.stew;

      checks = nixpkgs.lib.genAttrs systems (system: {
        stew = self.packages.${system}.stew;
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            git
            just
            # hc, for the runtime's tests
            (pkgs.callPackage ./nix/herdr-core.nix { })
          ];
        };
      });
    };
}
