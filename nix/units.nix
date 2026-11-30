# The hub's user units, as home-manager's `systemd.user` attrsets: the daemon on its sockets
# (`stew.socket`; `stew-box.socket` for the boxes of site `boxSite`, when there is one;
# `stew.service`),
# the hub's always-on hc core (`stew-hc.service`), `stew-reconnect.service` (at login), and
# the hourly timer (`stew-hourly.timer`:
# sessions export). ExecStart names the packages by store path. The daemon and the core are
# started through the user's login shell (`%s -lc`), so they have the PATH a terminal has:
# what host stews' agents may run is what the user may (they inherit the core's PATH), and
# the daemon finds there what it calls by name: git, ssh, hc, `stew` (hc's vias run `stew
# exec`), bento for the bento driver, opencode for the export of a host site's sessions.
{
  lib,
  stew,
  hc,
  boxSite,
}:
let
  login = command: "%s -lc 'exec ${command}'";
  sockets = [ "stew.socket" ] ++ lib.optional (boxSite != null) "stew-box.socket";
in
{
  # sockets in the state dir (paths without the uid, so bento's config can name them), told
  # apart by their names (`LISTEN_FDNAMES`): `host`, for the host CLI and host stews'
  # `STEW_HUB`, which may ask anything; and the one named after a site (by its short name),
  # the bento channel's host end for that site's boxes, which takes a box's calls and runs
  # them on that site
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

  sockets.stew-box = lib.mkIf (boxSite != null) {
    Unit.Description = "stew hub socket (the boxes of site ${boxSite})";
    Socket = {
      ListenStream = "%S/stew/box.sock";
      FileDescriptorName = boxSite;
      Service = "stew.service";
      SocketMode = "0600";
      DirectoryMode = "0700";
    };
    Install.WantedBy = [ "sockets.target" ];
  };

  services.stew = {
    Unit = {
      Description = "stew hub daemon";
      Requires = sockets;
      After = sockets;
    };
    # always on from login (and socket-activated, so a call before that starts it too).
    # What the daemon starts outlives it: a box's VM (bento detaches it from the session,
    # not from this unit's cgroup) and a host stew's hc core. With the default
    # control-group, a restart (as at a switch) killed every box it had started.
    Service = {
      ExecStart = login "${lib.getExe stew} daemon";
      # every socket, whichever started it
      Sockets = sockets;
      Environment = [ "GIT_TERMINAL_PROMPT=0" ];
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
      ExecStart = login "${hc}/bin/herdr-core serve";
      Restart = "always";
      RestartSec = 10;
    };
    Install.WantedBy = [ "default.target" ];
  };

  # at login (a reboot): every placed stew started and connected again, a stopped box with
  # placed stews booted, the machines of stews placed nowhere forgotten (`stew reconnect`,
  # a daemon call; it waits for the core). A placed stew is a running one; hc keeps it
  # connected from there (it redials a machine it lost, every <=30 s).
  services.stew-reconnect = {
    Unit = {
      Description = "stew: start and connect every placed stew";
      Wants = [ "stew.socket" ];
      After = [
        "stew.socket"
        "stew-hc.service"
      ];
    };
    Service = {
      Type = "oneshot";
      ExecStart = "${lib.getExe stew} reconnect";
      # a box's boot, then each stew's connect
      TimeoutStartSec = "15min";
    };
    Install.WantedBy = [ "default.target" ];
  };

  # hourly: every site's sessions into the transcripts repo (committed and pushed daily;
  # `down` exports and pushes itself), a daemon call
  services.stew-hourly = {
    Unit = {
      Description = "stew hourly: export sessions to the transcripts repo";
      Wants = [ "stew.socket" ];
      After = [ "stew.socket" ];
    };
    Service = {
      Type = "oneshot";
      ExecStart = "${lib.getExe stew} export";
    };
  };

  timers.stew-hourly = {
    Unit.Description = "stew hourly: sessions export";
    Timer = {
      OnCalendar = "hourly";
      Persistent = true;
      RandomizedDelaySec = 300;
    };
    Install.WantedBy = [ "timers.target" ];
  };
}
