{
  description = "stew — stews of repo clones in a box";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      # where the hub runs: hc ships linux builds only
      hubSystems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
    in
    {
      packages = forAll (pkgs: rec {
        # the hub's daemon and the CLI, on the host and in boxes (a bento tool)
        stew = pkgs.callPackage ./nix/package.nix { };
        default = stew;
      } // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
        # the agent runtime (the hub's core, `stew-hc.service`, and every box's)
        herdr-core = pkgs.callPackage ./nix/herdr-core.nix { };
      });

      # `services.stew` (nix/home-manager.nix): the hub on linux (hc's release builds)
      homeManagerModules.stew = import ./nix/home-manager.nix self hubSystems;
      homeManagerModules.default = self.homeManagerModules.stew;

      # the units as they are generated: store paths only, never a profile; the agents'
      # tools and bento (bento's module enabled) on their PATH; the linked files exist
      checks = nixpkgs.lib.genAttrs hubSystems (
        system:
        let
          lib = nixpkgs.lib;
          pkgs = import nixpkgs {
            inherit system;
            config.allowUnfreePredicate = p: lib.getName p == "claude-code";
          };
          stand-in-bento = pkgs.hello;
          # the module itself, evaluated with stand-ins for home-manager's options
          eval =
            extra:
            lib.evalModules {
              modules = [
                self.homeManagerModules.default
                extra
                {
                  options = with lib; {
                    assertions = mkOption { type = types.listOf types.attrs; };
                    home.packages = mkOption { type = types.listOf types.package; };
                    home.file = mkOption {
                      type = types.attrsOf types.anything;
                      default = { };
                    };
                    xdg.configFile = mkOption {
                      type = types.attrsOf types.anything;
                      default = { };
                    };
                    systemd.user = mkOption { type = types.attrsOf types.anything; };
                    programs.bento.enable = mkOption { type = types.bool; };
                    programs.bento.package = mkOption { type = types.package; };
                    programs.bento.settings = mkOption {
                      type = types.attrsOf types.anything;
                      default = { };
                    };
                  };
                  config.services.stew.enable = true;
                  config.services.stew.bento.enable = lib.mkDefault true;
                  config.programs.bento = {
                    enable = true;
                    package = stand-in-bento;
                  };
                  config._module.args.pkgs = pkgs;
                }
              ];
            };
          module = eval { };
          # hostSkills on: both agents' dirs link the two skills
          skilled = (eval { services.stew.hostSkills.enable = true; }).config;
          links = skilled.home.file // skilled.xdg.configFile;
          units = module.config.systemd.user;
          # without string context: the check doesn't build what the units name
          plain = builtins.unsafeDiscardStringContext (builtins.toJSON units);
          has = p: lib.hasInfix (builtins.unsafeDiscardStringContext p) plain;
          bad = builtins.filter has [
            ".nix-profile"
            "/etc/profiles"
            "/run/current-system"
            "%h/"
          ];
          path = builtins.unsafeDiscardStringContext (
            lib.head (builtins.filter (lib.hasPrefix "PATH=") units.services.stew-hc.Service.Environment)
          );
          onPath = p: lib.hasInfix (builtins.unsafeDiscardStringContext "${p}/bin") path;
        in
        {
          stew = self.packages.${system}.stew;
          units =
            assert lib.assertMsg (bad == [ ]) "the units name a profile: ${toString bad}";
            assert builtins.all (a: a.assertion) module.config.assertions;
            # the hub's core is hc's default session: no unit sets one
            assert lib.assertMsg (!lib.hasInfix "HC_SESSION" plain) "a unit sets HC_SESSION";
            assert lib.assertMsg (builtins.all onPath [
              pkgs.claude-code
              pkgs.opencode
              pkgs.nix
              pkgs.gnugrep
              stand-in-bento
            ]) "the agents' tools or bento are not on the units' PATH";
            pkgs.writeText "stew-units.json" plain;
          # herdr on: the panel's files and its layout, each linked from ./herdr
          herdr =
            let
              files = (eval { services.stew.herdr.enable = true; }).config.xdg.configFile;
            in
            # the layout shows the panel
            assert lib.hasInfix ''"mod": "stews"'' (builtins.readFile files."herdr-app/layouts/stews.json".source);
            pkgs.runCommand "stew-herdr" { } ''
              ${lib.concatMapStrings (f: ''
                test -f ${f.source}
              '') (lib.attrValues files)}
              touch $out
            '';
          # the linked files exist, and the stew skill is the one the binary carries
          host-skills = pkgs.runCommand "stew-host-skills" { } ''
            ${lib.concatMapStrings (f: ''
              test -f ${f.source}
            '') (lib.attrValues links)}
            s=${self.packages.${system}.stew}
            $s/bin/stew skill | cmp - $s/share/stew/skills/stew/SKILL.md
            touch $out
          '';
        }
      );

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            git
            just
          ]
          # hc, for the runtime's tests
          ++ lib.optional stdenv.hostPlatform.isLinux (pkgs.callPackage ./nix/herdr-core.nix { });
        };
      });
    };
}
