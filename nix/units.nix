# The hub's user units, as home-manager's `systemd.user` attrsets: the daemon on its two
# sockets (`stew.socket`, `stew-box.socket`, `stew.service`), the hub's always-on hc core
# (`stew-hc.service`), and the hourly timer (`stew-hourly.timer`: sessions export, the
# skills dir).
# Everything comes from store paths (never a profile): ExecStart names the packages, and
# PATH is built from them. Every unit's PATH reaches `stew` (hc's vias run `stew exec` by
# name), hc, git, ssh, sh and the coreutils, find, grep and sed the scripts use, plus
# `packages`: what the hub's core gives the agents it starts in host stews (they inherit
# its PATH), bento for the bento driver, and whatever else the module's options add.
{
  lib,
  pkgs,
  stew,
  hc,
  git ? pkgs.git,
  packages ? [ ],
}:
let
  path = lib.makeBinPath (
    [
      stew
      hc
      git
      pkgs.openssh
      pkgs.bash
      pkgs.coreutils
      pkgs.findutils
      pkgs.gnugrep
      pkgs.gnused
    ]
    ++ packages
  );
  env = [
    "PATH=${path}"
    "GIT_TERMINAL_PROMPT=0"
  ];
in
{
  # two sockets in the state dir (paths without the uid, so bento's config can name them),
  # told apart by their names (`LISTEN_FDNAMES`): the host's, for the host CLI and host
  # stews' `STEW_HUB`, which may ask anything; and the boxes', the bento channel's host end,
  # which may ask only a short list
  sockets.stew = {
    Unit.Description = "stew hub socket (the host's)";
    Socket = {
      ListenStream = "%S/stew/stew.sock";
      FileDescriptorName = "host";
      SocketMode = "0600";
      DirectoryMode = "0700";
    };
    Install.WantedBy = [ "sockets.target" ];
  };

  sockets.stew-box = {
    Unit.Description = "stew hub socket (the boxes')";
    Socket = {
      ListenStream = "%S/stew/box.sock";
      FileDescriptorName = "box";
      Service = "stew.service";
      SocketMode = "0600";
      DirectoryMode = "0700";
    };
    Install.WantedBy = [ "sockets.target" ];
  };

  services.stew = {
    Unit = {
      Description = "stew hub daemon";
      Requires = [
        "stew.socket"
        "stew-box.socket"
      ];
      After = [
        "stew.socket"
        "stew-box.socket"
      ];
    };
    # always on from login (and socket-activated, so a call before that starts it too).
    # What the daemon starts outlives it: a box's VM (bento detaches it from the session,
    # not from this unit's cgroup) and a host stew's hc core. With the default
    # control-group, a restart (as at a switch) killed every box it had started.
    Service = {
      ExecStart = "${lib.getExe stew} daemon";
      # both sockets, whichever started it
      Sockets = [
        "stew.socket"
        "stew-box.socket"
      ];
      Environment = env;
      KillMode = "process";
      Restart = "on-failure";
    };
    Install.WantedBy = [ "default.target" ];
  };

  # the hub's hc core, hc's default session (the one herdr-app and plain `hc` use): always
  # on, its own unit, so a restart of the daemon leaves the core and the agents' terminals
  # up. `serve` exits 0 at once while another core of the session holds its
  # lock (herdr-app or a shell started it first): retry every 10 s, never give up.
  services.stew-hc = {
    Unit = {
      Description = "stew hub hc core (herdr-core, the default session)";
      StartLimitIntervalSec = 0;
    };
    Service = {
      ExecStart = "${hc}/bin/herdr-core serve";
      Environment = env;
      Restart = "always";
      RestartSec = 10;
    };
    Install.WantedBy = [ "default.target" ];
  };

  # hourly: every site's sessions into the transcripts repo (committed and pushed daily;
  # `down` exports and pushes itself), then the skills dir boxes see (stew's own skills and
  # those of the `skills:` repo). Both are daemon calls; a failed export doesn't skip the
  # skills (`-`).
  services.stew-hourly = {
    Unit = {
      Description = "stew hourly: export sessions to the transcripts repo, assemble the skills dir";
      Wants = [ "stew.socket" ];
      After = [ "stew.socket" ];
    };
    Service = {
      Type = "oneshot";
      ExecStart = [
        "-${lib.getExe stew} export"
        "${lib.getExe stew} skills"
      ];
      Environment = env;
    };
  };

  timers.stew-hourly = {
    Unit.Description = "stew hourly: sessions export and skills";
    Timer = {
      OnCalendar = "hourly";
      Persistent = true;
      RandomizedDelaySec = 300;
    };
    Install.WantedBy = [ "timers.target" ];
  };
}
