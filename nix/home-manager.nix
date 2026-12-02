# services.stew on home-manager: stew (the daemon and the CLI), hc, the hub's units
# (./units.nix, systemd on Linux; ./launchd.nix, launchd agents on macOS): the daemon on its
# sockets, the always-on hc core, the reconnect at login and the hourly timer
# (sessions export to the transcripts repo), and `settings` as stew's config.yaml. The
# packages default to this flake's; the daemon and the core run with the PATH of the user's
# login shell, so what host stews' agents may run is what the user may.
# `hostSkills.enable` (off by default, on with `bento.enable`) links the stew skill and hc's
# stub, from the package, into one shared host skills dir (`hostSkills.dir`,
# ~/.agents/skills), which the host's agents and bento's boxes (`programs.bento.skillsFrom`)
# read from; stew knows no agent's own skills dir. `hostInstructions.enable` (on with
# `hostSkills.enable`) links the agents' global instructions (../agents/AGENTS.md: what an
# agent in a stew must do without loading a skill) to `hostInstructions.file`
# (~/.agents/AGENTS.md, which bento's `instructionsFrom` copies into boxes) and to each of
# `hostInstructions.links`, the host agents' global instruction files. `herdr.enable` (off by default) links the
# herdr-app `stews` panel and the `stews` layout that shows it (../herdr) into herdr-app's
# config dir, file by file (the dirs stay herdr-app's).
# With bento's module (`programs.bento`) imported, `bento.enable` (off by default) wires the
# boxes of the one bento site in `settings.sites` to the hub: its box socket, and stew's parts
# of bento's global config: the `stew` channel to that socket, stew and hc as box tools
# (pinned to this flake's rev), and `STEW_HUB` (skills in boxes are bento's: its
# `skillsFrom`). Each stew's cell gets its own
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
      the stew skill and hc's stub, linked into one shared skills dir (`hostSkills.dir`)
      from the stew package (`share/stew/skills`), store paths only. Point the host's agents'
      skills dirs and bento's `programs.bento.skillsFrom` at that dir. Independent of
      `enable`; on by default with `bento.enable`'';
    hostSkills.dir = lib.mkOption {
      type = lib.types.str;
      default = ".agents/skills";
      description = ''
        The shared skills dir, relative to HOME, that `hostSkills.enable` links the stew and
        herdr-core skills into (`<dir>/stew/SKILL.md`, `<dir>/herdr-core/SKILL.md`).
      '';
    };
    hostInstructions.enable = lib.mkOption {
      type = lib.types.bool;
      default = cfg.hostSkills.enable;
      defaultText = lib.literalExpression "config.services.stew.hostSkills.enable";
      description = ''
        The agents' global instructions (`share/stew/AGENTS.md`: the few rules every agent in
        a stew follows without loading a skill), linked to `hostInstructions.file` and to each
        of `hostInstructions.links`. Point bento's `programs.bento.instructionsFrom` at
        `hostInstructions.file` for boxes.
      '';
    };
    hostInstructions.file = lib.mkOption {
      type = lib.types.str;
      default = ".agents/AGENTS.md";
      description = "The shared instructions file, relative to HOME (next to the skills dir).";
    };
    hostInstructions.links = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [
        ".claude/CLAUDE.md"
        ".config/opencode/AGENTS.md"
        ".gemini/AGENTS.md"
      ];
      description = ''
        The host agents' global instruction files, relative to HOME, linked to the same file:
        claude's user CLAUDE.md, opencode's global AGENTS.md, agy's ~/.gemini/AGENTS.md.
        Home-manager owns them then: drop one from the list to keep your own.
      '';
    };
    herdr.enable = lib.mkEnableOption ''
      herdr-app's `stews` panel (`mods/stews`, every stew with its agents)
      and the `stews` layout (Herdr's main layout with the panel in place of spaces and
      agents), linked into `~/.config/herdr-app/`; switch to it once with
      `herdr-app do layout.switch '{"name":"stews"}'`. Independent of `enable`'';
    bento = {
      enable = lib.mkEnableOption ''
        the boxes of the bento site in `settings.sites` reaching the hub: its box socket
        (`stew-box.socket`, named after the site), and stew's parts of bento's global config
        (`programs.bento.settings`): the `stew` channel, stew and hc as tools, `STEW_HUB`
        (every cell of a box gets them; skills are bento's `skillsFrom`). Needs exactly one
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
    };
  };

  imports = [
    (lib.mkRemovedOptionModule [ "services" "stew" "bento" "skillsFrom" ] ''
      bento copies skills into boxes now: set `programs.bento.skillsFrom` (e.g.
      "~/.agents/skills", where `services.stew.hostSkills` links the stew skill).
    '')
  ];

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
          home.file = links cfg.hostSkills.dir;
        }
      ))
      (lib.mkIf cfg.hostInstructions.enable {
        home.file = lib.genAttrs ([ cfg.hostInstructions.file ] ++ cfg.hostInstructions.links) (_: {
          source = "${cfg.package}/share/stew/AGENTS.md";
        });
      })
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

        systemd.user = lib.mkIf (supported && pkgs.stdenv.hostPlatform.isLinux) (
          import ./units.nix {
            inherit lib;
            stew = cfg.package;
            hc = cfg.hcPackage;
            inherit boxSite;
          }
        );

        launchd.agents = lib.mkIf (supported && pkgs.stdenv.hostPlatform.isDarwin) (
          let
            home = config.home.homeDirectory;
          in
          import ./launchd.nix {
            inherit lib pkgs boxSite;
            stew = cfg.package;
            hc = cfg.hcPackage;
            # the daemon's default socket (stew's state dir, ~/.local/state/stew)
            hostSocket = "${home}/.local/state/stew/stew.sock";
            # the same socket bento's `stew` channel names
            boxSocket = lib.replaceStrings [ "~/" ] [ "${home}/" ] cfg.bento.hubSocket;
            logDir = "${home}/Library/Logs";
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
        # the stew skill in the shared skills dir, which bento's skillsFrom copies into boxes
        services.stew.hostSkills.enable = lib.mkDefault true;
        programs.bento.settings = {
          channels.stew.socket = cfg.bento.hubSocket;
          tools = {
            stew = "${cfg.bento.flake}#stew";
            hc = "${cfg.bento.flake}#herdr-core";
          };
          env.STEW_HUB = "/run/bento/stew.sock";
        };
      }
    )
    # the instructions beside the skills, which bento's instructionsFrom copies into boxes
    # (a bento that has the option)
    ++ lib.optional (options ? programs.bento.instructionsFrom) (
      lib.mkIf (cfg.bento.enable && cfg.hostInstructions.enable) {
        programs.bento.instructionsFrom = lib.mkDefault "~/${cfg.hostInstructions.file}";
      }
    )
  );
}
