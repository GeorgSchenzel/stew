# services.stew on home-manager: stew (the daemon and the CLI), hc, and the hub's units
# (./units.nix): the daemon on its two sockets, the always-on hc core, and the hourly timer
# (sessions export to the transcripts repo). The
# packages default to this flake's and nixpkgs'; the units use their store paths, never a
# profile, so what host stews' agents may run is `agentPackages` (and `extraPackages`).
# `hostSkills.enable` (off by default, on with `bento.enable`) links the stew skill and hc's
# stub, from the package, into the host's claude and opencode skills dirs. `herdr.enable` (off by default) links the
# herdr-app `stews` panel and the `stews` layout that shows it (../herdr) into herdr-app's
# config dir, file by file (the dirs stay herdr-app's).
# With bento's module (`programs.bento`) imported, `bento.enable` (off by default) adds
# stew's parts to bento's global config: the `stew` channel to the hub's box socket, stew and
# hc as box tools (pinned to this flake's rev), a copy of the host's skills dir
# (`bento.skillsFrom`) in both agents' skills dirs at each boot, and `STEW_HUB`. Each stew's cell gets its own `HC_SESSION` from stew; the hub's core is
# hc's default session.
self: systems:
{
  config,
  options,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.stew;
  system = pkgs.stdenv.hostPlatform.system;
  supported = builtins.elem system systems;
in
{
  options.services.stew = {
    enable = lib.mkEnableOption "stew's hub: the daemon on its sockets, the hc core and the hourly timer";
    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.stew;
      defaultText = lib.literalExpression "stew.packages.\${system}.stew";
      description = "The stew package (the daemon and the CLI).";
    };
    hcPackage = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.herdr-core;
      defaultText = lib.literalExpression "stew.packages.\${system}.herdr-core";
      description = "herdr-core (hc), the agent runtime: the hub's core and the CLI the daemon calls.";
    };
    agentPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = with pkgs; [
        claude-code
        opencode
        nix
        gawk
        diffutils
        patch
        gnutar
        gzip
        xz
        unzip
        ripgrep
        fd
        jq
        curl
        less
        which
        file
        procps
        gnumake
      ];
      defaultText = lib.literalExpression "with pkgs; [ claude-code opencode nix gawk diffutils patch gnutar gzip xz unzip ripgrep fd jq curl less which file procps gnumake ]";
      description = ''
        What agents in host stews have on PATH, besides stew's own (stew, hc, git, ssh, sh,
        coreutils, find, grep, sed): the hub's core starts them with its unit's PATH, which
        is built from store paths, never a profile. claude and opencode (claude-code is
        unfree), nix (a project's own tools come from its `nix develop`), and the usual
        command-line tools. The daemon and the hourly export find opencode here too.
        Agents in boxes get their tools from bento's config instead.
      '';
    };
    extraPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = lib.optional (config.programs.bento.enable or false) config.programs.bento.package;
      defaultText = lib.literalExpression "lib.optional config.programs.bento.enable config.programs.bento.package";
      example = lib.literalExpression "[ inputs.bento.packages.\${system}.bento pkgs.gh ]";
      description = ''
        More on the units' PATH, after `agentPackages`: bento for the bento driver (by
        default bento's own `programs.bento.package` when that is enabled), and a git
        helper that the git config names without a path (home-manager's `programs.git`
        and `programs.gh` write theirs by store path; one git can't find fails the clone
        and the pushed check, so every remove is refused).
      '';
    };
    hostSkills.enable = lib.mkEnableOption ''
      the stew skill and hc's stub for the host's own agents: linked into
      `~/.claude/skills/` and `~/.config/opencode/skills/` from the stew package
      (`share/stew/skills`), store paths only. Independent of `enable`; on by default with
      `bento.enable`, so boxes get the stew skill with the host's skills (`bento.skillsFrom`)'';
    herdr.enable = lib.mkEnableOption ''
      herdr-app's `stews` panel (`mods/stews`, every stew with its agents)
      and the `stews` layout (Herdr's main layout with the panel in place of spaces and
      agents), linked into `~/.config/herdr-app/`; switch to it once with
      `herdr-app do layout.switch '{"name":"stews"}'`. Independent of `enable`'';
    herdr.liveFrom = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "/home/me/src/stew/herdr";
      description = ''
        With `herdr.enable`: link the panel's files to this checkout's `herdr/` dir instead of
        the store, so edits there show in herdr-app at once (to work on the panel).
      '';
    };
    bento = {
      enable = lib.mkEnableOption ''
        stew's parts of bento's global config (`programs.bento.settings`): the `stew` channel,
        stew and hc as tools, the host's skills (`skillsFrom`), `STEW_HUB` (every cell of a box gets them). Off by default: bento must be able to fetch and build `flake` (a tool it can't
        build fails the box's boot)'';
      flake = lib.mkOption {
        type = lib.types.str;
        default = "github:GeorgSchenzel/stew/${self.rev or "master"}";
        defaultText = lib.literalExpression ''"github:GeorgSchenzel/stew/''${stew.rev}"'';
        description = ''
          The flake bento builds the box tools from (`#stew` and `#herdr-core`, hc), pinned: by
          default this flake's own rev.
        '';
      };
      site = lib.mkOption {
        type = lib.types.str;
        default = "desktop";
        description = ''
          The site (`sites:` in stew's config.yaml, a bento one) whose boxes reach the hub
          through `stew-box.socket`: what a box asks there is done on this site. bento's
          channels are the same for every box, so this is the one site of boxes.
        '';
      };
      hubSocket = lib.mkOption {
        type = lib.types.str;
        default = "~/.local/state/stew/box.sock";
        description = ''
          The `stew` channel's host socket: the hub's socket for the boxes of `site`,
          `stew-box.socket`'s `%S/stew/box.sock`, which takes only what a box may ask (bento
          expands `~`; set this when `XDG_STATE_HOME` is not `~/.local/state`). Not the
          host's `stew.sock`: every process in every cell reaches the channel.
        '';
      };
      skillsFrom = lib.mkOption {
        type = lib.types.str;
        default = "~/.claude/skills";
        description = ''
          The host dir whose skills every box gets a copy of at boot, into both
          `~/.claude/skills` and `~/.config/opencode/skills`: what the host's agent has, the
          boxed agent has. bento expands `~` and follows links inside the dir (home-manager's
          links into the store arrive as files). A missing dir fails a box's boot (bento's
          rule for `copy`); `hostSkills.enable`, on by default with `bento.enable`, puts the
          stew skill in the default dir.
        '';
      };
    };
  };

  config = lib.mkMerge (
    [
      (lib.mkIf cfg.hostSkills.enable (
        let
          skill = n: { source = "${cfg.package}/share/stew/skills/${n}/SKILL.md"; };
          links = dir: {
            "${dir}/stew/SKILL.md" = skill "stew";
            "${dir}/herdr-core/SKILL.md" = skill "herdr-core";
          };
        in
        {
          home.file = links ".claude/skills";
          xdg.configFile = links "opencode/skills";
        }
      ))
      (lib.mkIf cfg.herdr.enable {
        xdg.configFile = lib.listToAttrs (
          map (
            f:
            lib.nameValuePair "herdr-app/${f}" {
              source =
                if cfg.herdr.liveFrom == null then
                  "${../herdr}/${f}"
                else
                  config.lib.file.mkOutOfStoreSymlink "${cfg.herdr.liveFrom}/${f}";
            }
          ) [
            "mods/stews/main.js"
            "mods/stews/mod.json"
            "mods/stews/play.svg"
            "layouts/stews.json"
          ]
        );
      })
      (lib.mkIf cfg.enable {
        assertions = [
          {
            assertion = supported;
            message = "stew's hub is only packaged for ${lib.concatStringsSep ", " systems} (hc's release builds).";
          }
        ];

        home.packages = lib.mkIf supported [
          cfg.package
          cfg.hcPackage
        ];

        systemd.user = lib.mkIf supported (
          import ./units.nix {
            inherit lib pkgs;
            stew = cfg.package;
            hc = cfg.hcPackage;
            # the git the user's config is written for (helpers by store path)
            git = config.programs.git.package or pkgs.git;
            boxSite = cfg.bento.site;
            packages = cfg.agentPackages ++ cfg.extraPackages;
          }
        );
      })
    ]
    # only with bento's module imported (its options exist)
    ++ lib.optional (options ? programs.bento.settings) (
      lib.mkIf cfg.bento.enable {
        # the stew skill among the host's skills, which boxes get
        services.stew.hostSkills.enable = lib.mkDefault true;
        programs.bento.settings = {
          channels.stew.socket = cfg.bento.hubSocket;
          tools = {
            stew = "${cfg.bento.flake}#stew";
            hc = "${cfg.bento.flake}#herdr-core";
          };
          # the host's skills dir, copied into both agents' dirs at each boot: no host mount
          # (a box sees a change at its next start)
          copy = [
            {
              guest = "~/.claude/skills";
              host = cfg.bento.skillsFrom;
            }
            {
              guest = "~/.config/opencode/skills";
              host = cfg.bento.skillsFrom;
            }
          ];
          env.STEW_HUB = "unix:/run/bento/stew.sock";
        };
      }
    )
  );
}
