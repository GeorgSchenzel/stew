//! `status`: every stew from the notes mirror as it is (never waiting on the network: the
//! daemon's refresher fetches it, `daemon::refresher`), with where it is placed (the site's full name, `<node>/<site>`) and the
//! site's word for it from the sites (one
//! call each), its agents (one call to hc), and whether it is blocked (a `needs` that is not
//! done), and what a command is doing to it right now. Done stews are listed for two weeks
//! after their last commit, and while they are placed; deleted ones never (one asked for by
//! its id is shown). The board is the view every client
//! renders as it comes (`board`): the stews by state, in order. A box's call is warned only
//! about its own branch (`Warn`). A stew that is up has its repos' state as they are now
//! (one exec each, `scripts/repos.sh`, no fetch), read at most every `CLONES_TTL` and
//! again after a command on it. `repo ls`: the repos stews have used, from their locks.

use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::daemon::Hub;
use crate::driver::{self, Driver};
use crate::error::{Result, fail};
use crate::id;
use crate::inspect;
use crate::notes::{last_line, parse_lock};
use crate::proto::{Group, Reply, Repo, RepoState, Stew};
use crate::runtime::{Hc, Machine};
use crate::url::{owner_name, repo_name};

/// The board's states in order; any other state comes after them, by name. `broken`: a
/// stew whose `stew.yaml` does not read (its state unknown), first, to be fixed.
const STATES: [&str; 4] = [BROKEN, "active", "backlog", "done"];

/// The state of a stew whose `stew.yaml` does not read.
pub const BROKEN: &str = "broken";

/// How long a done stew stays listed after its last commit.
pub const DONE_LISTED: i64 = 14 * 24 * 60 * 60;

/// How long a stew's repo state is used before it is read again (the panel asks every 5 s).
pub const CLONES_TTL: Duration = Duration::from_secs(30);

/// A stew's repo state as it was read, and when; why not, when it could not be.
pub struct Clones {
    at: Instant,
    read: std::result::Result<Vec<RepoState>, String>,
}

/// The board: the stews by state (`STATES`, then any other by name), each state's by its
/// last commit, the most recent first.
pub fn board(mut stews: Vec<Stew>) -> Vec<Group> {
    let rank = |state: &str| {
        STATES
            .iter()
            .position(|s| *s == state)
            .unwrap_or(STATES.len())
    };
    stews.sort_by(|a, b| {
        (rank(&a.state), &a.state, b.updated).cmp(&(rank(&b.state), &b.state, a.updated))
    });
    let mut groups: Vec<Group> = Vec::new();
    for s in stews {
        match groups.last_mut() {
            Some(g) if g.state == s.state => g.stews.push(s),
            _ => groups.push(Group {
                state: s.state.clone(),
                stews: vec![s],
            }),
        }
    }
    groups
}

/// Whose branches a status call is warned about (a `stew.yaml` or `stew.lock` that does not
/// read): the host's, every one, each named; a box's, its caller's own (none when it runs in
/// no stew). The sites' and the other warnings go to every caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Warn<'a> {
    Every,
    Own(Option<&'a str>),
}

impl Warn<'_> {
    fn of(self, id: &str) -> bool {
        match self {
            Warn::Every => true,
            Warn::Own(caller) => caller == Some(id),
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Why a placed stew, the site's word for it `live`, can't be reached now; none when hc has
/// its machine connected.
fn problem(live: Option<&str>, machine: Option<&Machine>) -> Option<String> {
    match (live, machine) {
        (Some("down"), _) => Some("box stopped".into()),
        (Some(w), _) if w != "up" => Some(w.into()),
        (_, None) => Some("not connected".into()),
        (_, Some(m)) if m.state == "connected" => None,
        (_, Some(m)) if m.why.is_empty() => Some(m.state.clone()),
        (_, Some(m)) => Some(format!("{}: {}", m.state, m.why)),
    }
}

impl Hub {
    pub fn status(&self, config: &Config, one: Option<&str>, warn: Warn) -> Result<Reply> {
        let mut warnings = Vec::new();
        let sites = self.sites(config);
        for (name, listed) in &sites.0 {
            if let Err(e) = listed {
                warnings.push(format!("site {name}: {e}"));
            }
        }
        let branches = self.branches(config, &mut warnings)?;
        // a place named like a stew whose branch the mirror lacks: said once
        for (name, listed) in &sites.0 {
            for id in listed.iter().flat_map(|l| l.keys()) {
                if id::looks_like(id) && !branches.iter().any(|b| &b.id == id) {
                    warnings.push(format!(
                        "site {name}: {id} looks like a stew, but there is no branch stew/{id}"
                    ));
                }
            }
        }
        let mut stews = Vec::new();
        for b in branches {
            // one that does not read is listed, broken, with why: hidden, it would look gone
            let (meta, error) = match b.meta() {
                Ok(m) => (m, None),
                Err(e) => {
                    if warn.of(&b.id) {
                        warnings.push(format!("stew/{}: {e}", b.id));
                    }
                    let meta = crate::notes::Meta {
                        state: BROKEN.into(),
                        ..Default::default()
                    };
                    (meta, Some(e.to_string()))
                }
            };
            // a deleted stew is not listed and says nothing, unless it is asked for
            let said = meta.state != "deleted" || one == Some(b.id.as_str());
            let [_, lock, log] = b.files;
            let repos = parse_lock(lock.as_deref().unwrap_or("")).unwrap_or_else(|e| {
                if said && warn.of(&b.id) {
                    warnings.push(format!("stew/{}: {e}", b.id));
                }
                vec![]
            });
            let at = sites.find(&b.id).unwrap_or_else(|e| {
                if said {
                    warnings.push(e.to_string());
                }
                None
            });
            stews.push(Stew {
                last: log.as_deref().and_then(last_line),
                log: log.filter(|_| one == Some(b.id.as_str())),
                site: at.map(|(s, _)| config.full(s)),
                live: at.map(|(_, w)| w.to_string()),
                id: b.id,
                state: meta.state,
                title: meta.title,
                summary: meta.summary,
                needs: meta.needs,
                from: meta.from,
                error,
                repos,
                updated: b.updated,
                ..Stew::default()
            });
        }
        let done: BTreeSet<String> = stews
            .iter()
            .filter(|s| s.state == "done")
            .map(|s| s.id.clone())
            .collect();
        for s in &mut stews {
            s.blocked = s
                .needs
                .iter()
                .filter(|n| !done.contains(*n))
                .cloned()
                .collect();
        }
        let now = now();
        match one {
            Some(id) => {
                stews.retain(|s| s.id == id);
                if stews.is_empty() {
                    return Err(fail!("no stew {id}"));
                }
            }
            None => stews.retain(|s| match s.state.as_str() {
                "deleted" => false,
                "done" => s.site.is_some() || now - s.updated < DONE_LISTED,
                _ => true,
            }),
        }

        // placed means running: what keeps one from being reached, while it lasts (none while
        // a command works on it: placing and taking down pass through all of these)
        let busy = self.busy_ids().clone();
        if stews.iter().any(|s| s.site.is_some()) {
            match Hc.machines() {
                Ok(machines) => {
                    for s in stews.iter_mut().filter(|s| !busy.contains_key(&s.id)) {
                        s.problem = problem(s.live.as_deref(), machines.get(&s.id));
                    }
                }
                Err(e) => warnings.push(format!("connections unknown: {e}")),
            }
        }
        if stews.iter().any(|s| s.live.as_deref() == Some("up")) {
            match Hc.agents() {
                Ok(mut by) => {
                    for s in &mut stews {
                        s.agents = by.remove(&s.id).unwrap_or_default();
                    }
                }
                Err(e) => warnings.push(format!("agents unknown: {e}")),
            }
        }
        // up: its repos as they are now, every stew's at once (a failure is a warning)
        let read: Vec<(usize, std::result::Result<Vec<RepoState>, String>)> =
            std::thread::scope(|scope| {
                let jobs: Vec<_> = stews
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.live.as_deref() == Some("up"))
                    .filter_map(|(i, s)| {
                        let (site, _) = sites.find(&s.id).ok()??;
                        let (_, cfg) = config.site(Some(site)).ok()?;
                        let driver = driver::for_site(&cfg, &self.paths, &self.socket);
                        let (id, busy) = (s.id.clone(), busy.contains_key(&s.id));
                        Some((
                            i,
                            scope.spawn(move || self.clones(driver.as_ref(), &id, busy)),
                        ))
                    })
                    .collect();
                jobs.into_iter()
                    .filter_map(|(i, job)| Some((i, job.join().ok()??)))
                    .collect()
            });
        for (i, r) in read {
            match r {
                Ok(c) => stews[i].clones = c,
                Err(e) => warnings.push(format!("{}'s repos: {e}", stews[i].id)),
            }
        }
        // one stew: its URLs, while it is up
        if let [s] = &mut stews[..]
            && one.is_some()
            && s.live.as_deref() == Some("up")
            && let Ok(Some((site, _))) = sites.find(&s.id)
        {
            let (_, cfg) = config.site(Some(site))?;
            match driver::for_site(&cfg, &self.paths, &self.socket).ports(&s.id) {
                Ok(p) => s.ports = p,
                Err(e) => warnings.push(format!("{}'s URLs: {e}", s.id)),
            }
        }
        for s in &mut stews {
            s.busy = busy.get(&s.id).map(|doing| doing.to_string());
        }
        // the default first: what a client offers to place on
        let default_site = config.site(None).ok().map(|(n, _)| n);
        let mut sites: Vec<String> = config.sites().into_keys().collect();
        sites.sort_by_key(|n| Some(n) != default_site.as_ref());
        Ok(Reply::Status {
            groups: board(stews),
            sites,
            default_site,
            warnings,
        })
    }

    /// A stew's repo state: the last read while it is younger than `CLONES_TTL`, else read
    /// now (never starting it). While a command works on it, only what was read before (none
    /// once the command ends).
    fn clones(
        &self,
        driver: &dyn Driver,
        id: &str,
        busy: bool,
    ) -> Option<std::result::Result<Vec<RepoState>, String>> {
        let slot = self.clones_slot(id);
        let mut last = slot.lock().unwrap_or_else(|p| p.into_inner());
        match last.as_ref() {
            Some(c) if busy || c.at.elapsed() < CLONES_TTL => return Some(c.read.clone()),
            _ if busy => return None,
            _ => {}
        }
        let read = inspect::repos(driver, id).map_err(|e| e.to_string());
        *last = Some(Clones {
            at: Instant::now(),
            read: read.clone(),
        });
        Some(read)
    }

    pub fn repos(&self, config: &Config) -> Result<Reply> {
        let mut warnings = Vec::new();
        let used = self.used_repos(config, &mut warnings)?;
        let repos = used
            .iter()
            .map(|r| {
                let shared = used.iter().filter(|o| repo_name(o) == repo_name(r)).count() > 1;
                Repo {
                    name: if shared {
                        owner_name(r)
                    } else {
                        repo_name(r).to_string()
                    },
                    remote: r.clone(),
                }
            })
            .collect();
        Ok(Reply::Repos { repos, warnings })
    }
}
