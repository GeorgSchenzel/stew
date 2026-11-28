//! `status`: every stew of the model from the notes mirror (fetched when older than
//! `FETCH_TTL`), with its placement from the hub's state, each placed one's word from its
//! site (one call per site), its agents (one call to hc), and whether it is blocked (a
//! `needs` that is not done). Done stews are listed for two weeks after their last commit,
//! and while they are placed. `repo ls`: the repos stews have used, from their locks.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{Config, DriverKind};
use crate::daemon::{FETCH_TTL, Hub};
use crate::driver;
use crate::error::{Result, fail};
use crate::notes::{last_line, parse_lock, parse_meta};
use crate::proto::{Reply, Repo, Stew};
use crate::runtime::Hc;
use crate::url::{owner_name, repo_name};

/// How long a done stew stays listed after its last commit.
pub const DONE_LISTED: i64 = 14 * 24 * 60 * 60;

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Hub {
    pub fn status(&self, config: &Config, one: Option<&str>) -> Result<Reply> {
        let mut warnings = Vec::new();
        let placed: BTreeMap<String, String> = {
            let f = self.state.lock().unwrap_or_else(|p| p.into_inner());
            f.state
                .stews
                .iter()
                .map(|(id, p)| (id.clone(), p.site.clone()))
                .collect()
        };
        let mut stews = Vec::new();
        for b in self.branches(config, FETCH_TTL, &mut warnings)? {
            let [meta, lock, log] = b.files;
            let meta = match parse_meta(meta.as_deref().unwrap_or("")) {
                Ok(Some(m)) => m,
                // not a stew of this model
                Ok(None) => continue,
                Err(e) => {
                    warnings.push(format!("stew/{}: {e}", b.id));
                    continue;
                }
            };
            let repos = parse_lock(lock.as_deref().unwrap_or("")).unwrap_or_else(|e| {
                warnings.push(format!("stew/{}: {e}", b.id));
                vec![]
            });
            stews.push(Stew {
                last: log.as_deref().and_then(last_line),
                log: log.filter(|_| one == Some(b.id.as_str())),
                site: placed.get(&b.id).cloned(),
                id: b.id,
                state: meta.state,
                title: meta.title,
                summary: meta.summary,
                needs: meta.needs,
                from: meta.from,
                repos,
                updated: b.updated,
                ..Stew::default()
            });
        }
        // placed, but not on the mirror (yet): listed all the same
        for (id, site) in &placed {
            if !stews.iter().any(|s| &s.id == id) {
                stews.push(Stew {
                    id: id.clone(),
                    state: "unknown".into(),
                    site: Some(site.clone()),
                    ..Stew::default()
                });
            }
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
            None => stews
                .retain(|s| s.state != "done" || s.site.is_some() || now - s.updated < DONE_LISTED),
        }

        // each site with placed stews among these: one call
        let sites: BTreeSet<String> = stews.iter().filter_map(|s| s.site.clone()).collect();
        for site in sites {
            let words = config.site(Some(&site)).map(|(_, cfg)| {
                let d = driver::for_site(&cfg, &self.paths, &self.socket);
                (cfg.driver, d.stews())
            });
            for s in stews.iter_mut().filter(|s| s.site.as_ref() == Some(&site)) {
                s.live = Some(match &words {
                    Ok((_, Ok(w))) => match w.get(&s.id) {
                        Some(w) => w.clone(),
                        // a stopped box lists no cells; one that lists others has none
                        // of this stew
                        None if w.is_empty() && matches!(&words, Ok((DriverKind::Bento, _))) => {
                            "not running".into()
                        }
                        None => "missing".into(),
                    },
                    _ => "unreachable".into(),
                });
            }
            match words {
                Ok((_, Err(e))) => warnings.push(format!("site {site}: {e}")),
                Err(e) => warnings.push(format!("site {site}: {e}")),
                _ => {}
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
        // one stew: its URLs, while it is up
        if let [s] = &mut stews[..]
            && one.is_some()
            && s.live.as_deref() == Some("up")
            && let Some(site) = &s.site
        {
            let (_, cfg) = config.site(Some(site))?;
            match driver::for_site(&cfg, &self.paths, &self.socket).ports(&s.id) {
                Ok(p) => s.ports = p,
                Err(e) => warnings.push(format!("{}'s URLs: {e}", s.id)),
            }
        }
        Ok(Reply::Status { stews, warnings })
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
