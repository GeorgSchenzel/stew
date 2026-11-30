# The hub on macOS, as home-manager's `launchd.agents` (the counterpart of ./units.nix): the
# daemon (`stew`), a watchdog for the hub's hc core (`stew-hc`), `stew-reconnect` (at login) and
# `stew-hourly` (sessions export). In the gui domain (the user's login session), as hc
# wants its core. No socket activation: the daemon binds its sockets itself (`--box-socket`
# for the boxes of site `boxSite`), and is up from login. launchd orders nothing, so the
# reconnect waits for the daemon's socket. As on Linux, the daemon and the core start
# through the user's login shell, for the PATH a terminal has. Logs:
# ~/Library/Logs/stew-<agent>.log.
{
  lib,
  pkgs,
  stew,
  hc,
  boxSite,
  # absolute paths: the host's socket (the daemon's default, `stew.sock`) and the boxes'
  hostSocket,
  boxSocket,
  logDir,
}:
let
  # `login <argv…>`: exec it through the user's login shell. launchd may not set SHELL;
  # then the shell of the user's record.
  login = pkgs.writeShellScript "stew-login" ''
    shell=''${SHELL:-$(/usr/bin/dscl . -read "/Users/$(/usr/bin/id -un)" UserShell | /usr/bin/awk '{print $2}')}
    exec "''${shell:-/bin/zsh}" -lc 'exec "$@"' stew-login "$@"
  '';
  log = name: {
    StandardOutPath = "${logDir}/stew-${name}.log";
    StandardErrorPath = "${logDir}/stew-${name}.log";
  };
  # the reconnect is a daemon call: wait (<= 60 s) for the daemon's socket first
  reconnect = pkgs.writeShellScript "stew-reconnect" ''
    for _ in $(seq 60); do
      [ -S ${lib.escapeShellArg hostSocket} ] && break
      sleep 1
    done
    exec ${lib.getExe stew} reconnect
  '';
in
{
  stew = {
    enable = true;
    config = {
      ProgramArguments = [
        "${login}"
        (lib.getExe stew)
        "daemon"
      ]
      ++ lib.optionals (boxSite != null) [
        "--box-socket"
        "${boxSite}=${boxSocket}"
      ];
      EnvironmentVariables.GIT_TERMINAL_PROMPT = "0";
      RunAtLoad = true;
      # restarted when it fails (systemd's Restart=on-failure)
      KeepAlive.SuccessfulExit = false;
      # what the daemon starts outlives it: a box's VM and a host stew's hc core
      # (systemd's KillMode=process)
      AbandonProcessGroup = true;
    }
    // log "daemon";
  };

  # the hub's hc core, hc's default session (the one herdr-app and plain `hc` use). On macOS
  # `serve` doesn't stay in the foreground: it hands the core to launchd in the login
  # session (`hc --hc-launchd`, no job of its own stays) and exits, and it exits at once
  # while a core of the session runs. So launchd can't supervise the core: this agent is a
  # watchdog, `serve` at login and every 60 s, which starts the core again when it's gone.
  stew-hc = {
    enable = true;
    config = {
      ProgramArguments = [
        "${login}"
        "${hc}/bin/herdr-core"
        "serve"
      ];
      RunAtLoad = true;
      StartInterval = 60;
      AbandonProcessGroup = true;
    }
    // log "hc";
  };

  # at login: every placed stew started and connected again (`stew reconnect`)
  stew-reconnect = {
    enable = true;
    config = {
      ProgramArguments = [ "${reconnect}" ];
      RunAtLoad = true;
    }
    // log "reconnect";
  };

  # hourly: every site's sessions into the transcripts repo; launchd runs one missed while
  # asleep at wake
  stew-hourly = {
    enable = true;
    config = {
      ProgramArguments = [
        (lib.getExe stew)
        "export"
      ];
      StartCalendarInterval = [ { Minute = 0; } ];
    }
    // log "hourly";
  };
}
