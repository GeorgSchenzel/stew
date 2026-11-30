//! `~/.config/stew/config.yaml`.

use std::collections::BTreeMap;
use std::fs;

use serde::Deserialize;

use crate::error::{Result, fail};
use crate::paths::Paths;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The notes repo (every stew's `stew/<id>` branch).
    pub artifacts: Option<String>,
    /// The transcripts repo.
    pub transcripts: Option<String>,
    /// This device's name (default: its hostname): a site's full name is `<node>/<site>`.
    pub node: Option<String>,
    /// The site stews are placed on when none is named (with one site: that one).
    pub default_site: Option<String>,
    /// The agent `--start` and `agent` use when none is given (default `claude`).
    pub agent: Option<String>,
    /// The model for that agent (passed through as `--model`).
    pub model: Option<String>,
    /// Where stews are placed, by name. None: stews are only branches (`new --backlog`).
    pub sites: Option<BTreeMap<String, Site>>,
    /// The host's own sessions for the export (off when absent).
    pub host_sessions: Option<HostSessions>,
}

/// `host_sessions:`: the host's agent sessions the export reads besides the sites'.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostSessions {
    /// claude config dirs (`~/.claude`, …): each one's `projects/` is read.
    #[serde(default)]
    pub claude: Vec<String>,
}

/// A site: a driver and its settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub driver: DriverKind,
    /// bento: the box its stews are cells of (default `stews`, `DEFAULT_BOX`).
    #[serde(default, rename = "box")]
    pub box_name: Option<String>,
    /// host: the dir that holds the stews' dirs (default `~/projects/stews`).
    #[serde(default)]
    pub root: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverKind {
    Bento,
    Host,
}

/// The box of a bento site that names none.
pub const DEFAULT_BOX: &str = "stews";

impl Site {
    /// bento: the box its stews are cells of.
    pub fn box_name(&self) -> &str {
        self.box_name.as_deref().unwrap_or(DEFAULT_BOX)
    }
}

impl Config {
    /// The config file, or the defaults when there is none.
    pub fn load(paths: &Paths) -> Result<Self> {
        let file = paths.config_file();
        match fs::read_to_string(&file) {
            Ok(text) if text.trim().is_empty() => Ok(Config::default()),
            Ok(text) => serde_yaml::from_str(&text).map_err(|e| fail!("{}: {e}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(fail!("cannot read {}: {e}", file.display())),
        }
    }

    pub fn artifacts(&self, paths: &Paths) -> Result<&str> {
        self.artifacts.as_deref().ok_or_else(|| {
            fail!(
                "no notes repo: set `artifacts:` in {}",
                paths.config_file().display()
            )
        })
    }

    /// This device's name: `node:`, else its hostname.
    pub fn node(&self) -> String {
        self.node.clone().unwrap_or_else(hostname)
    }

    /// A site's full name, `<node>/<site>`: what leaves this machine (the board, the
    /// transcripts' paths) or tells machines apart.
    pub fn full(&self, site: &str) -> String {
        format!("{}/{site}", self.node())
    }

    /// Every configured site (none without `sites:`).
    pub fn sites(&self) -> BTreeMap<String, Site> {
        self.sites.clone().unwrap_or_default()
    }

    /// The named site, else `default_site:`, else the only one; none configured: a word
    /// that stews can only be branches here.
    pub fn site(&self, name: Option<&str>) -> Result<(String, Site)> {
        let mut sites = self.sites();
        let names = || sites_list(&self.sites());
        let name = match (name.or(self.default_site.as_deref()), sites.len()) {
            (_, 0) => {
                return Err(fail!(
                    "no site is configured (`sites:` in ~/.config/stew/config.yaml): stews are made with --backlog only"
                ));
            }
            (Some(n), _) => n.to_string(),
            (None, 1) => sites.keys().next().cloned().unwrap_or_default(),
            (None, _) => {
                return Err(fail!(
                    "which site? there are several ({}) and no `default_site:`: name one with --site",
                    names()
                ));
            }
        };
        match sites.remove(&name) {
            Some(s) => Ok((name, s)),
            None => Err(fail!("no site '{name}' (sites: {})", names())),
        }
    }
}

fn sites_list(sites: &BTreeMap<String, Site>) -> String {
    sites.keys().cloned().collect::<Vec<_>>().join(", ")
}

/// This host's name, `host` when it has none.
fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: a plain syscall writing into a buffer of the length given
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    let name = String::from_utf8_lossy(buf.split(|&b| b == 0).next().unwrap_or_default())
        .replace('/', "-");
    if ok && !name.is_empty() {
        name
    } else {
        "host".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        let c: Config = serde_yaml::from_str(
            "artifacts: git@gitlab.com:a/notes.git\nextra: 1\nsites: {bento: {driver: bento}}\n",
        )
        .unwrap();
        assert_eq!(c.artifacts.as_deref(), Some("git@gitlab.com:a/notes.git"));
        // one site: the default
        assert_eq!(c.site(None).unwrap().0, "bento");
        assert_eq!(c.site(None).unwrap().1.driver, DriverKind::Bento);
        assert!(c.site(Some("nope")).is_err());
        // several and no default_site: which one is the caller's to say (`site:` is no key)
        let c: Config =
            serde_yaml::from_str("site: b\nsites: {b: {driver: bento}, h: {driver: host}}\n")
                .unwrap();
        let e = c.site(None).unwrap_err().to_string();
        assert!(e.contains("several (b, h)") && e.contains("--site"), "{e}");
        assert_eq!(c.site(Some("h")).unwrap().0, "h");
        // no `sites:`, or none in it: no site
        for text in ["artifacts: x\n", "sites: {}\n", "sites:\n"] {
            let c: Config = serde_yaml::from_str(text).unwrap();
            assert!(c.sites().is_empty(), "{text}");
            let e = c.site(None).unwrap_err().to_string();
            assert!(e.contains("no site is configured"), "{e}");
            assert!(c.site(Some("bento")).is_err());
        }
        let c: Config = serde_yaml::from_str(
            "sites:\n  h: {driver: host, root: /x}\n  d: {driver: bento, box: dev}\n  e: {driver: bento}\ndefault_site: h\n",
        )
        .unwrap();
        assert_eq!(c.site(None).unwrap().1.root.as_deref(), Some("/x"));
        assert_eq!(c.site(Some("e")).unwrap().1.box_name(), DEFAULT_BOX);
        assert_eq!(c.site(Some("d")).unwrap().1.box_name(), "dev");
        assert!(c.site(Some("desktop")).is_err());
        assert!(serde_yaml::from_str::<Config>("sites: {a: {driver: nono}}").is_err());
        assert!(serde_yaml::from_str::<Config>("sites: {a: {driver: host, rot: /x}}").is_err());
        let c: Config = serde_yaml::from_str("host_sessions: {claude: [~/.claude]}").unwrap();
        assert_eq!(c.host_sessions.unwrap().claude, ["~/.claude"]);
        assert!(Config::default().host_sessions.is_none());
        assert!(serde_yaml::from_str::<Config>("host_sessions: {opencode: [x]}").is_err());
    }

    /// The file as the home-manager module writes it (`pkgs.formats.yaml`).
    #[test]
    fn reads_what_the_module_writes() {
        let c: Config = serde_yaml::from_str(
            "%YAML 1.1\n---\nartifacts: git@h:x/notes.git\ndefault_site: bento\nnode: desktop\nsites:\n  bento:\n    box: stews\n    driver: bento\n  host:\n    driver: host\n    root: ~/projects/stews\ntranscripts: git@h:x/tr.git\n",
        )
        .unwrap();
        assert_eq!(c.site(None).unwrap().0, "bento");
        assert_eq!(c.full("bento"), "desktop/bento");
        let c: Config = serde_yaml::from_str("%YAML 1.1\n---\nartifacts: a\nsites: {}\n").unwrap();
        assert!(c.sites().is_empty());
        // a default_site that is no site
        let c: Config =
            serde_yaml::from_str("default_site: x\nsites: {b: {driver: bento}}\n").unwrap();
        assert!(
            c.site(None)
                .unwrap_err()
                .to_string()
                .contains("no site 'x' (sites: b)")
        );
    }

    #[test]
    fn node_and_full_names() {
        let c: Config = serde_yaml::from_str("node: laptop\n").unwrap();
        assert_eq!(c.full("bento"), "laptop/bento");
        #[cfg(target_os = "linux")]
        let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
        #[cfg(not(target_os = "linux"))]
        let host = {
            let out = std::process::Command::new("/bin/hostname")
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(Config::default().node(), host.trim());
    }
}
