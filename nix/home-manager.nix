# services.stew on home-manager: stew (the daemon and the CLI), hc, the hub's units
# (./units.nix): the daemon on its sockets, the always-on hc core, the reconnect at login
# and the hourly timer
# (sessions export to the transcripts repo), and `settings` as stew's config.yaml. The
# packages default to this flake's; the daemon and the core run with the PATH of the user's
# login shell, so what host stews' agents may run is what the user may.
# `hostSkills.enable` (off by default, on with `bento.enable`) links the stew skill and hc's
# stub, from the package, into the host's claude and opencode skills dirs. `herdr.enable` (off by default) links the
# herdr-app `stews` panel and the `stews` layout that shows it (../herdr) into herdr-app's
# config dir, file by file (the dirs stay herdr-app's).
# With bento's module (`programs.bento`) imported, `bento.enable` (off by default) wires the
# boxes of the one bento site in `settings.sites` to the hub: its box socket, and stew's parts
# of bento's global config: the `stew` channel to that socket, stew and hc as box tools
# (pinned to this flake's rev), a copy of the host's skills dir (`bento.skillsFrom`) in both
# agents' skills dirs at each boot, and `STEW_HUB`. Each stew's cell gets its own
# `HC_SESSION` from stew; the hub's core is hc's default session.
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
  yaml = pkgs.formats.yaml { };
  # the bento sites of `settings`; with bento's module and `bento.enable`, the one of them
  # whose boxes reach the hub (`boxSite`, else none: no box socket)
  bentoSites = lib.attrNames (
    lib.filterAttrs (_: s: (s.driver or null) == "bento") (cfg.settings.sites or { })
  );
  wired = (options ? programs.bento.settings) && cfg.bento.enable;
  boxSite = if wired && lib.length bentoSites == 1 then lib.head bentoSites else null;
in
{
  options.services.stew = {
    enable = lib.mkEnableOption "stew's hub: the daemon on its sockets, the hc core and the hourly timer";
    settings = lib.mkOption {
      type = yaml.type;
      default = { };
      example = lib.literalExpression ''
        {
          artifacts = "git@gitlab.com:me/agent-notes.git";
          transcripts = "git@gitlab.com:me/agent-transcripts.git";
        }
      '';
      description = ''
        stew's config (README, Config), written to `~/.config/stew/config.yaml`, its keys as
        stew has them. Empty (the default): no file is written, and one written by hand is
        read.
      '';
    };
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
    bento = {
      enable = lib.mkEnableOption ''
        the boxes of the bento site in `settings.sites` reaching the hub: its box socket
        (`stew-box.socket`, named after the site), and stew's parts of bento's global config
        (`programs.bento.settings`): the `stew` channel, stew and hc as tools, the host's
        skills (`skillsFrom`), `STEW_HUB` (every cell of a box gets them). Needs exactly one
        bento site: bento's channels are the same for every box. Off by default: bento must
        be able to fetch and build `flake` (a tool it can't build fails the box's boot)'';
      flake = lib.mkOption {
        type = lib.types.str;
        default = "github:GeorgSchenzel/stew/${self.rev or "master"}";
        defaultText = lib.literalExpression ''"github:GeorgSchenzel/stew/''${stew.rev}"'';
        description = ''
          The flake bento builds the box tools from (`#stew` and `#herdr-core`, hc), pinned: by
          default this flake's own rev.
        '';
      };
      hubSocket = lib.mkOption {
        type = lib.types.str;
        default = "~/.local/state/stew/box.sock";
        description = ''
          The `stew` channel's host socket: the hub's socket for the boxes of the bento site,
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
            lib.nameValuePair "herdr-app/${f}" { source = "${../herdr}/${f}"; }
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

        # the daemon reads it per request: a switch applies it without a restart
        xdg.configFile."stew/config.yaml" = lib.mkIf (cfg.settings != { }) {
          source = yaml.generate "stew-config.yaml" cfg.settings;
        };

        systemd.user = lib.mkIf supported (
          import ./units.nix {
            inherit lib;
            stew = cfg.package;
            hc = cfg.hcPackage;
            inherit boxSite;
          }
        );
      })
    ]
    # only with bento's module imported (its options exist)
    ++ lib.optional (options ? programs.bento.settings) (
      lib.mkIf cfg.bento.enable {
        assertions = [
          {
            assertion = lib.length bentoSites == 1;
            message =
              if bentoSites == [ ] then
                "services.stew.bento.enable wires the boxes of the bento site in services.stew.settings.sites to the hub, and it has none."
              else
                "services.stew.settings.sites has several bento sites (${lib.concatStringsSep ", " bentoSites}): bento's channels are the same for every box, so only one site of boxes can be wired to the hub (services.stew.bento.enable).";
          }
        ];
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
          env.STEW_HUB = "/run/bento/stew.sock";
        };
      }
    )
  );
}
