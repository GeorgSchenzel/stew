//! The hub's commands on stews: new, up, down, add, set, push and pull, agent, export, and
//! where `exec` and `enter` run. A stew is placed on the site that lists a place of its id (bento: a
//! cell, host: a dir); the hub keeps no record of it, it asks the sites. The daemon reaches
//! a placed stew only through its site's driver; all git in clones and `notes/` runs where
//! the stew lives, through `exec` (`inspect`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::agent;
use crate::config::Config;
use crate::daemon::{FETCH_TTL, Hub, progress};
use crate::driver::{self, Driver, ExecOpts};
use crate::error::{Error, Result, fail};
use crate::id;
use crate::inspect::{self, CLONE, LOCK, SET, SYNC, sh};
use crate::notes::{self, lock_yaml, parse_lock};
use crate::proto::{LockEntry, Reply};
use crate::refs::{RemoteRefs, ls_remotes};
use crate::runtime::{self, Hc};
use crate::transcripts::{self, Exported, Transcripts};
use crate::url::{looks_like_url, normalize, owner_name, repo_name};

/// How long `reconnect` waits for the hub's core to answer (it starts beside the daemon).
const CORE_WAIT: Duration = Duration::from_secs(60);

/// How long `repo add`'s clone may take.
const ADD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// How long each of `set`'s steps in a placed stew may take (the second pushes).
const SET_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How long `push` and `pull` may take, all repos together.
const SYNC_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Marks a stew busy for one command, with what it is doing (status shows it); another
/// command on it at once is refused. When it ends, the stew's repo state is read again.
struct Busy<'a> {
    hub: &'a Hub,
    id: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        // what status read of its repos is from before
        self.hub.forget_clones(&self.id);
        self.hub.busy_ids().remove(&self.id);
    }
}

pub struct NewArgs {
    pub repos: Vec<String>,
    pub title: Option<String>,
    pub brief: Option<String>,
    pub backlog: bool,
    pub site: Option<String>,
    pub start: bool,
    pub agent: Option<String>,
    pub model: Option<String>,
    /// The claude account of the stew's place (`CLAUDE_ACCOUNT` in its env), never stored.
    pub account: Option<String>,
    /// The stew the caller runs in.
    pub from: Option<String>,
}

/// A clone to make where a stew is placed.
#[derive(Debug, Clone, PartialEq)]
struct Checkout {
    dir: String,
    remote: String,
    /// Empty: the remote's default.
    branch: String,
    /// With no branch: the commit to detach at (empty: none).
    commit: String,
}

impl Hub {
    fn busy(&self, id: &str, doing: &'static str) -> Result<Busy<'_>> {
        let mut busy = self.busy_ids();
        if let Some(with) = busy.get(id) {
            return Err(fail!("stew {id} is busy with another command ({with})"));
        }
        busy.insert(id.to_string(), doing);
        Ok(Busy {
            hub: self,
            id: id.to_string(),
        })
    }

    pub(crate) fn driver(
        &self,
        config: &Config,
        site: Option<&str>,
    ) -> Result<(String, Box<dyn Driver>)> {
        let (name, site) = config.site(site)?;
        Ok((name, driver::for_site(&site, &self.paths, &self.socket)))
    }

    /// What every configured site lists, one call each.
    pub fn sites(&self, config: &Config) -> Sites {
        Sites(
            config
                .sites()
                .into_iter()
                .map(|(name, site)| {
                    let listed = driver::for_site(&site, &self.paths, &self.socket).stews();
                    (name, listed)
                })
                .collect(),
        )
    }

    /// The site a stew is placed on, if any (see `Sites::placed`).
    pub fn placed(&self, config: &Config, id: &str) -> Result<Option<String>> {
        self.sites(config).placed(id)
    }

    /// A placed stew's site and its driver.
    fn placed_driver(&self, config: &Config, id: &str) -> Result<(String, Box<dyn Driver>)> {
        id::check(id)?;
        let site = self
            .placed(config, id)?
            .ok_or_else(|| fail!("stew {id} is not placed (`stew up {id}` places it)"))?;
        self.driver(config, Some(&site))
    }

    pub fn new_stew(&self, config: &Config, a: NewArgs) -> Result<Reply> {
        let title = a.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
        if let Some(f) = &a.from {
            id::check(f)?;
        }
        if a.brief
            .as_ref()
            .is_some_and(|b| b.len() > crate::proto::MAX_BRIEF)
        {
            return Err(fail!(
                "the brief is longer than {} bytes",
                crate::proto::MAX_BRIEF
            ));
        }
        if a.backlog && (a.site.is_some() || a.start) {
            return Err(fail!("--site and --start place it: not with --backlog"));
        }
        if a.start && a.brief.is_none() {
            return Err(fail!("--start needs --brief"));
        }
        if (a.agent.is_some() || a.model.is_some()) && !a.start {
            return Err(fail!("--agent and --model go with --start"));
        }
        if a.backlog && a.account.is_some() {
            return Err(fail!(
                "--account goes with a placed stew: not with --backlog"
            ));
        }
        // the place's env (the account is the cell's: its agent inherits it)
        let env = agent::account_env(a.account.as_deref())?;
        // the agent's command line, checked before anything exists
        let launch = if a.start {
            // the account on its command line too: a host's place has no env of its own
            let choice = agent::choose(
                config,
                a.agent.as_deref(),
                a.model.as_deref(),
                a.account.as_deref(),
            );
            Some((
                choice.agent.clone(),
                agent::command(&choice, agent::BRIEF_TASK)?,
            ))
        } else {
            None
        };
        // where: the site named, else the caller's own, else the default; never while a
        // site can't be asked (what it has is unknown)
        let place = if a.backlog {
            None
        } else {
            let sites = self.sites(config);
            sites.all_answered("placing a new stew")?;
            let site = match (&a.site, &a.from) {
                (Some(s), _) => Some(s.clone()),
                (None, Some(f)) => sites.find(f)?.map(|(s, _)| s.to_string()),
                (None, None) => None,
            };
            Some(self.driver(config, site.as_deref())?)
        };
        let notes_remote = normalize(config.artifacts(&self.paths)?)?;
        let mut warnings = Vec::new();
        let remotes = a
            .repos
            .iter()
            .map(|r| self.resolve(config, r, &mut warnings))
            .collect::<Result<Vec<_>>>()?;
        let dirs: Vec<String> = remotes.iter().map(|r| repo_name(r).to_string()).collect();
        check_dirs(&dirs)?;
        // the first lock: the repos it was made with (their branches and commits are the
        // hook's to record, once it is placed)
        let lock: Vec<LockEntry> = dirs
            .iter()
            .zip(&remotes)
            .map(|(dir, remote)| LockEntry {
                name: dir.clone(),
                remote: Some(remote.clone()),
                ..LockEntry::default()
            })
            .collect();

        let state = if a.backlog { "backlog" } else { "active" };
        let mut files = vec![
            (
                "stew.yaml",
                notes::initial_meta(state, title, a.from.as_deref()),
            ),
            (
                "LOG.md",
                notes::initial_log(&id::today(), a.from.as_deref()),
            ),
        ];
        if let Some(b) = &a.brief {
            files.push(("BRIEF.md", b.clone()));
        }
        if !lock.is_empty() {
            files.push(("stew.lock", lock_yaml(&lock)));
        }
        let subject = match title {
            Some(t) => format!("created: {t}"),
            None => "created".into(),
        };
        let id = {
            let mirror = self.mirror(config)?;
            let _lock = self.mirror_lock();
            mirror.claim(&files, &subject)?
        };
        progress(&format!("{id}: claimed stew/{id}"));
        let Some((site, driver)) = place else {
            return Ok(Reply::Created {
                id,
                agent: None,
                warnings,
            });
        };
        let clones: Vec<Checkout> = lock
            .iter()
            .map(|e| Checkout {
                dir: e.name.clone(),
                remote: e.remote.clone().unwrap_or_default(),
                branch: String::new(),
                commit: String::new(),
            })
            .collect();
        let busy = self.busy(&id, "placing")?;
        self.place(
            &id,
            &site,
            driver.as_ref(),
            &env,
            &notes_remote,
            &clones,
            &mut warnings,
        )
        .map_err(|e| {
            fail!("stew {id} exists, but placing it failed: {e} (`stew up {id}` tries again)")
        })?;
        drop(busy);
        let agent = match launch {
            None => None,
            Some((name, argv)) => {
                progress(&format!("{id}: starting {name} on the brief"));
                let address = driver
                    .root(&id)
                    .and_then(|root| Hc.run(&id, &name, &argv, &root))
                    .map_err(|e| fail!("stew {id} is placed, but its agent did not start: {e}"))?;
                Some(address)
            }
        };
        Ok(Reply::Created {
            id,
            agent,
            warnings,
        })
    }

    /// Places a stew from its lock; one placed already (a site lists it) is only started and
    /// connected again.
    pub fn up(&self, config: &Config, id: &str, site: Option<&str>) -> Result<Reply> {
        id::check(id)?;
        let mut warnings = Vec::new();
        // from asking the sites (and reading its lock) to placing it, one command on it at a
        // time (a `repo drop` meanwhile would be undone)
        let _busy = self.busy(id, "bringing up")?;
        let sites = self.sites(config);
        if let Some((on, _)) = sites.find(id)? {
            if site.is_some_and(|s| s != on) {
                return Err(fail!(
                    "stew {id} is placed on {on} (`stew down {id}` first to move it)"
                ));
            }
            let (_, driver) = self.driver(config, Some(on))?;
            progress(&format!("{id}: starting it on {on}"));
            warnings.extend(driver.start(id)?);
            connect(driver.as_ref(), id, &mut warnings);
            return Ok(Reply::Done { warnings });
        }
        // on no site that answered: placed nowhere only if every site did
        sites.all_answered(&format!("placing stew {id}"))?;
        let (site, driver) = self.driver(config, site)?;
        let branch = self
            .branches(config, Duration::ZERO, &mut warnings)?
            .into_iter()
            .find(|b| b.id == id)
            .ok_or_else(|| fail!("no stew {id} (no branch stew/{id})"))?;
        if branch.meta()?.state == "deleted" {
            return Err(Error::Refused(format!(
                "stew {id} is deleted: set its state back first: stew set {id} state=backlog"
            )));
        }
        let lock = branch.lock()?;
        let clones = clones_from(id, &lock, &mut warnings)?;
        let notes_remote = normalize(config.artifacts(&self.paths)?)?;
        self.place(
            id,
            &site,
            driver.as_ref(),
            &[],
            &notes_remote,
            &clones,
            &mut warnings,
        )?;
        Ok(Reply::Done { warnings })
    }

    /// Every placed stew started (a stopped box with placed stews boots) and connected
    /// again, and the machines of stews placed nowhere forgotten: a placed stew is a running
    /// one, after a reboot too (`stew-reconnect.service`, at login). A stew that is busy is
    /// left to its command; each failure is a warning.
    pub fn reconnect(&self, config: &Config) -> Result<Reply> {
        let mut warnings = Vec::new();
        let end = std::time::Instant::now() + CORE_WAIT;
        let machines = loop {
            match Hc.machines() {
                Ok(m) => break m,
                Err(e) if std::time::Instant::now() >= end => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        };
        // what a site has that is a stew (a dir on a host may be anything)
        let stews: BTreeSet<String> = self
            .branches(config, FETCH_TTL, &mut warnings)?
            .into_iter()
            .map(|b| b.id)
            .collect();
        let sites = self.sites(config);
        let mut placed = BTreeSet::new();
        for (name, listed) in &sites.0 {
            let listed = match listed {
                Ok(l) => l,
                Err(e) => {
                    warnings.push(format!("site {name}: {e}"));
                    continue;
                }
            };
            let (_, driver) = self.driver(config, Some(name))?;
            for id in listed.keys().filter(|id| stews.contains(*id)) {
                placed.insert(id.clone());
                let Ok(_busy) = self.busy(id, "reconnecting") else {
                    continue;
                };
                progress(&format!("{id}: starting it on {name}"));
                match driver.start(id) {
                    Ok(w) => warnings.extend(w),
                    Err(e) => {
                        warnings.push(format!("{id}: {e}"));
                        continue;
                    }
                }
                connect(driver.as_ref(), id, &mut warnings);
            }
        }
        // a stew's machine (reached by its via) with no place left, only when every site said
        if sites.all_answered("forgetting machines").is_ok() {
            for (name, m) in machines {
                if m.target == runtime::via(&name) && !placed.contains(&name) {
                    progress(&format!("{name}: placed nowhere, forgetting its machine"));
                    if let Err(e) = Hc.disconnect(&name) {
                        warnings.push(format!("{name}: {e}"));
                    }
                }
            }
        }
        Ok(Reply::Done { warnings })
    }

    /// Makes the stew's place on the site, clones `notes/` (with the lock hook) and the
    /// repos, and connects it to the runtime (a failure to connect is a warning). A place
    /// that is there already is a placed stew: the driver refuses. A failure to clone takes the place
    /// off the site again. The caller holds the stew busy and found it on no site. `env`:
    /// the place's own (`--account`).
    #[allow(clippy::too_many_arguments)]
    fn place(
        &self,
        id: &str,
        site: &str,
        driver: &dyn Driver,
        env: &[(String, String)],
        notes_remote: &str,
        clones: &[Checkout],
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        progress(&format!("{id}: placing it on {site}"));
        driver.create(id, env)?;
        let cloned = (|| -> Result<()> {
            let mut args = vec![notes_remote.to_string(), id.to_string()];
            for c in clones {
                args.extend([
                    c.dir.clone(),
                    c.remote.clone(),
                    c.branch.clone(),
                    c.commit.clone(),
                ]);
            }
            let dirs: Vec<&str> = clones.iter().map(|c| c.dir.as_str()).collect();
            progress(format!("{id}: cloning notes {}", dirs.join(" ")).trim_end());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = driver.exec(id, &sh(CLONE, &args), None, false, None)?;
            if !out.ok() {
                return Err(fail!("cloning failed: {}", out.reason()));
            }
            warnings.extend(
                out.stdout()
                    .lines()
                    .filter_map(|l| l.strip_prefix("W "))
                    .map(String::from),
            );
            Ok(())
        })();
        if let Err(e) = cloned {
            let mut msg = e.to_string();
            if let Err(e2) = driver.remove(id) {
                msg.push_str(&format!("; removing what was made failed too: {e2}"));
            }
            return Err(fail!("{msg}"));
        }
        connect(driver, id, warnings);
        Ok(())
    }

    /// Takes a stew off its site: the pushed check, its agents stopped, the site's sessions
    /// exported, the check again, the last lock written on its branch (through the mirror,
    /// as every lock the hub writes; with `done`, its state done in the same commit), then
    /// its place removed. Each refusal (`force` makes them warnings) leaves it placed and
    /// connected, its branch as it was.
    pub fn down(&self, config: &Config, id: &str, force: bool, done: bool) -> Result<Reply> {
        let (site, driver) = self.placed_driver(config, id)?;
        let driver = driver.as_ref();
        let _busy = self.busy(id, "taking down")?;
        let mut warnings = Vec::new();

        // a first check: a refusal here changes nothing
        progress(&format!("{id}: checking that everything is pushed"));
        verify(driver, id, force, "", &mut warnings)?;
        let undo = |warnings: &mut Vec<String>, e: Error| -> Error {
            connect(driver, id, warnings);
            e
        };
        // first its machine is forgotten: one still there would start the stew's core again
        // through its via (a failure is a warning)
        if let Err(e) = Hc.disconnect(id) {
            warnings.push(format!("disconnecting {id} from the runtime: {e}"));
        }
        // then everything in it stops, its agents and their core with it (in a box its cell;
        // on a host its core, and what else still runs is named), so nothing writes while it
        // is checked and removed
        progress(&format!(
            "{id}: stopping its agents and what else runs in it"
        ));
        match driver.stop(id) {
            Ok(w) => warnings.extend(w),
            Err(e) if force => warnings.push(format!("{e} (--force)")),
            Err(e) => {
                return Err(undo(
                    &mut warnings,
                    Error::Refused(format!(
                        "{e}, nothing taken down (--force anyway; its agents may still run)"
                    )),
                ));
            }
        }
        // the site's sessions, its own among them (fail-closed: they stay in the box's
        // HOME, but an export that fails now may fail for good)
        progress(&format!("{id}: exporting the sessions on {site}"));
        match self.export_site(config, driver, &site, id, &mut warnings) {
            Ok(()) => {}
            Err(e) if force => warnings.push(format!("sessions not exported (--force): {e}")),
            Err(e) => {
                return Err(undo(
                    &mut warnings,
                    Error::Refused(format!(
                        "exporting the sessions failed, nothing taken down (its agents were stopped; --force anyway): {e}"
                    )),
                ));
            }
        }
        // checked again right before it goes: what was done since the first check (an agent
        // finishing as it stopped, a shell still open) is not lost silently
        progress(&format!("{id}: checking again"));
        let when = " (since the first check; its agents were stopped)";
        if let Err(e) = verify(driver, id, force, when, &mut warnings) {
            return Err(undo(&mut warnings, e));
        }
        // the last lock: what is checked out now, all of it on its remotes; closed, its state
        // done beside it
        let what = if done { "lock and state done" } else { "lock" };
        progress(&format!("{id}: writing its {what}"));
        let res = driver
            .exec(id, &sh(LOCK, &["print"]), None, false, None)
            .and_then(|out| match out.ok() {
                true => parse_lock(&out.stdout()),
                false => Err(fail!("{}", out.reason())),
            })
            .and_then(|lock| {
                let mirror = self.mirror(config)?;
                let _last = self.mirror_lock();
                mirror.ensure()?;
                mirror.fetch()?;
                // in the https form `up` clones (an scp-style origin of a host stew's clone,
                // say); a remote that isn't a URL stays as it is
                let lock: Vec<LockEntry> = lock
                    .into_iter()
                    .map(|mut e| {
                        if let Some(n) = e.remote.as_deref().and_then(|r| normalize(r).ok()) {
                            e.remote = Some(n);
                        }
                        e
                    })
                    .collect();
                let lock = lock_yaml(&lock);
                let mut files = vec![("stew.lock", lock.as_str())];
                let yaml;
                if done {
                    let branch = mirror
                        .branches()?
                        .into_iter()
                        .find(|b| b.id == id)
                        .ok_or_else(|| fail!("no branch stew/{id}"))?;
                    yaml = notes::with_state(branch.files[0].as_deref().unwrap_or(""), "done")?;
                    files.push(("stew.yaml", yaml.as_str()));
                }
                let message = if done {
                    "stew: lock, state done"
                } else {
                    "stew: lock"
                };
                mirror.commit_files(id, &files, message)
            });
        match res {
            Ok(()) => {}
            Err(e) if force => warnings.push(format!("no last {what} (--force): {e}")),
            Err(e) => {
                return Err(undo(
                    &mut warnings,
                    fail!("writing its last {what} failed, nothing taken down: {e}"),
                ));
            }
        }
        progress(&format!("{id}: taking it off {site}"));
        driver.remove(id)?;
        self.publish(config, true, &mut warnings);
        Ok(Reply::Done { warnings })
    }

    /// Clones a repo into a placed stew, on its default branch.
    pub fn add(&self, config: &Config, id: &str, repo: &str) -> Result<Reply> {
        let (_, driver) = self.placed_driver(config, id)?;
        let mut warnings = Vec::new();
        let remote = self.resolve(config, repo, &mut warnings)?;
        let dir = repo_name(&remote).to_string();
        check_dirs(std::slice::from_ref(&dir))?;
        let _busy = self.busy(id, "adding a repo")?;
        progress(&format!("{id}: cloning {dir}"));
        // never a prompt, never forever
        let argv = [
            "env",
            "GIT_TERMINAL_PROMPT=0",
            "git",
            "clone",
            "-q",
            "--",
            &remote,
            &dir,
        ]
        .map(String::from);
        let out = driver.exec(id, &argv, None, false, Some(ADD_TIMEOUT))?;
        if !out.ok() {
            return Err(fail!("cloning {remote} into {id} failed: {}", out.reason()));
        }
        Ok(Reply::Done { warnings })
    }

    /// Takes a repo out of a stew: `name` is its clone's name in the lock. Placed: the
    /// pushed check of that clone (refused on unpushed work unless `force`), the clone
    /// removed; the next notes commit (or `down`) records the lock. Not placed: a new lock on
    /// its branch, through the mirror (the lock is the tool's own file).
    pub fn drop_repo(&self, config: &Config, id: &str, name: &str, force: bool) -> Result<Reply> {
        id::check(id)?;
        check_dirs(&[name.to_string()])?;
        let mut warnings = Vec::new();
        let Some(site) = self.placed(config, id)? else {
            // as `up` from reading the lock to placing it: one at a time
            let _busy = self.busy(id, "dropping a repo")?;
            let mirror = self.mirror(config)?;
            let _last = self.mirror_lock();
            mirror.ensure()?;
            mirror.fetch()?;
            let branch = mirror
                .branches()?
                .into_iter()
                .find(|b| b.id == id)
                .ok_or_else(|| fail!("no stew {id} (no branch stew/{id})"))?;
            let mut lock = branch.lock()?;
            let before = lock.len();
            lock.retain(|e| e.name != name);
            if lock.len() == before {
                return Err(fail!("stew {id}'s lock has no repo {name}"));
            }
            progress(&format!("{id}: writing its lock without {name}"));
            mirror.commit_files(
                id,
                &[("stew.lock", &lock_yaml(&lock))],
                &format!("stew: lock without {name}"),
            )?;
            return Ok(Reply::Done { warnings });
        };
        let (_, driver) = self.driver(config, Some(&site))?;
        let driver = driver.as_ref();
        let _busy = self.busy(id, "dropping a repo")?;
        progress(&format!(
            "{id}: checking that everything in {name} is pushed"
        ));
        match inspect::check(driver, id, Some(name)) {
            Ok(check) => {
                warnings.extend(check.warnings);
                if !check.findings.is_empty() {
                    let list = check.findings.join("\n  ");
                    if !force {
                        return Err(Error::Refused(format!(
                            "not everything in {id}'s {name} is pushed, nothing dropped (--force loses it):\n  {list}"
                        )));
                    }
                    warnings.push(format!("lost (--force):\n  {list}"));
                }
            }
            Err(e) if force => warnings.push(format!("not verified (--force): {e}")),
            Err(e) => {
                return Err(Error::Refused(format!(
                    "cannot verify that everything in {id}'s {name} is pushed, nothing dropped: {e}"
                )));
            }
        }
        progress(&format!("{id}: removing {name}"));
        let argv = ["rm", "-rf", "--", name].map(String::from);
        let out = driver.exec(id, &argv, None, false, None)?;
        if !out.ok() {
            return Err(fail!("removing {name} from {id} failed: {}", out.reason()));
        }
        // its agents may be at work in notes/: the lock is the next notes commit's, or
        // `down`'s, as after `repo add`
        Ok(Reply::Done { warnings })
    }

    /// `stew set <id> <key>=<value>`; `state` is the only key. The state is written on its
    /// `stew.yaml`'s own line (the rest of the file as it was). Not placed: a commit on its
    /// branch through the mirror. Placed: a commit in its `notes/`, pushed from there
    /// (`scripts/set.sh`), so the clone and the remote never part, unless `notes/` was ahead
    /// of its remote already (the push would carry those too: the commit stays, a warning
    /// says so); `deleted` only once it is taken down.
    pub fn set(&self, config: &Config, id: &str, key: &str, value: &str) -> Result<Reply> {
        id::check(id)?;
        if key != "state" {
            return Err(fail!("stew set knows no key {key} (the keys: state)"));
        }
        if !notes::STATES.contains(&value) {
            return Err(fail!(
                "state {value}: not one of {}",
                notes::STATES.join(", ")
            ));
        }
        let message = format!("stew: state {value}");
        let _busy = self.busy(id, "setting its state")?;
        let Some(site) = self.placed(config, id)? else {
            let mirror = self.mirror(config)?;
            let _last = self.mirror_lock();
            mirror.ensure()?;
            mirror.fetch()?;
            let branch = mirror
                .branches()?
                .into_iter()
                .find(|b| b.id == id)
                .ok_or_else(|| fail!("no stew {id} (no branch stew/{id})"))?;
            let yaml = notes::with_state(branch.files[0].as_deref().unwrap_or(""), value)?;
            progress(&format!("{id}: writing state {value} on stew/{id}"));
            mirror.commit_files(id, &[("stew.yaml", &yaml)], &message)?;
            return Ok(Reply::Done { warnings: vec![] });
        };
        if value == "deleted" {
            return Err(Error::Refused(format!(
                "stew {id} is placed on {site}: take it down first (`stew down {id}`)"
            )));
        }
        let (_, driver) = self.driver(config, Some(&site))?;
        let run = |args: &[&str], stdin: Option<&[u8]>| -> Result<String> {
            let out = driver.exec(id, &sh(SET, args), stdin, false, Some(SET_TIMEOUT))?;
            if out.code == 3
                && let Some(why) = out
                    .stdout()
                    .lines()
                    .last()
                    .and_then(|l| l.strip_prefix("R "))
            {
                return Err(Error::Refused(format!(
                    "stew {id}: {why}; its state is not set"
                )));
            }
            if !out.ok() {
                return Err(fail!(
                    "setting stew {id}'s state in its notes/ failed: {}",
                    out.reason()
                ));
            }
            Ok(out.stdout())
        };
        let read = run(&["read", id], None)?;
        let (head, yaml) = read
            .split_once('\n')
            .ok_or_else(|| fail!("setting stew {id}'s state: notes/ said nothing"))?;
        let new = notes::with_state(yaml, value)?;
        let mut warnings = Vec::new();
        if new != yaml {
            progress(&format!("{id}: committing state {value} in its notes/"));
            let out = run(&["write", id, head, &message], Some(new.as_bytes()))?;
            warnings.extend(
                out.lines()
                    .filter_map(|l| l.strip_prefix("W "))
                    .map(String::from),
            );
        }
        Ok(Reply::Done { warnings })
    }

    /// `stew push` (`pull` false) or `stew pull` of a stew that is up: each clone and
    /// `notes/` on its branch, never forced (`scripts/sync.sh`), a line each.
    pub fn sync(&self, config: &Config, id: &str, pull: bool) -> Result<Reply> {
        id::check(id)?;
        let what = if pull { "pull" } else { "push" };
        let sites = self.sites(config);
        let (site, word) = match sites.find(id)? {
            Some(at) => at,
            None => {
                sites.all_answered(&format!("sure where stew {id} is"))?;
                return Err(Error::Refused(format!(
                    "stew {id} is not placed: nothing to {what}"
                )));
            }
        };
        if word != "up" {
            return Err(Error::Refused(format!(
                "stew {id} is {word} on {site} (`stew up {id}` first)"
            )));
        }
        let (_, driver) = self.driver(config, Some(site))?;
        let _busy = self.busy(id, if pull { "pulling" } else { "pushing" })?;
        progress(&format!("{id}: {what}ing its repos and notes/"));
        let out = driver.exec(id, &sh(SYNC, &[what]), None, true, Some(SYNC_TIMEOUT))?;
        if !out.ok() {
            return Err(fail!("{what} in stew {id} failed: {}", out.reason()));
        }
        let (mut lines, mut failed, mut done) = (Vec::new(), false, false);
        for line in out.stdout().lines() {
            match line.split_at(line.len().min(2)) {
                _ if done => return Err(fail!("{what} in stew {id}: unexpected output: {line}")),
                _ if line == "DONE" => done = true,
                ("O " | "S ", rest) => lines.push(rest.to_string()),
                ("F ", rest) => {
                    failed = true;
                    lines.push(rest.to_string());
                }
                _ => return Err(fail!("{what} in stew {id}: unexpected output: {line}")),
            }
        }
        if !done {
            return Err(fail!("{what} in stew {id}: it ended early"));
        }
        Ok(Reply::Synced {
            lines,
            failed,
            warnings: vec![],
        })
    }

    /// A repo argument as a remote: a URL as it is (its https form), or a name (`name`, or
    /// `owner/name` when two used repos share it) of a repo some stew's lock has.
    fn resolve(&self, config: &Config, arg: &str, warnings: &mut Vec<String>) -> Result<String> {
        if looks_like_url(arg) {
            return normalize(arg);
        }
        let used = self.used_repos(config, warnings)?;
        let found: Vec<&String> = used
            .iter()
            .filter(|r| repo_name(r) == arg || owner_name(r) == arg)
            .collect();
        match found.as_slice() {
            [one] => Ok(one.to_string()),
            [] => Err(fail!(
                "no stew has used a repo named {arg}: give its URL (`stew repo ls` lists the used ones)"
            )),
            many => Err(fail!(
                "{arg} names several repos ({}): give owner/name",
                many.iter()
                    .map(|r| owner_name(r))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Every repo a stew's lock names (its https form), each once, sorted.
    pub fn used_repos(&self, config: &Config, warnings: &mut Vec<String>) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for b in self.branches(config, FETCH_TTL, warnings)? {
            if b.meta().is_err() {
                continue;
            }
            let Ok(lock) = parse_lock(b.files[1].as_deref().unwrap_or("")) else {
                warnings.push(format!("stew/{}: its stew.lock is not readable", b.id));
                continue;
            };
            for remote in lock.into_iter().filter_map(|e| e.remote) {
                if let Ok(r) = normalize(&remote)
                    && !out.iter().any(|o| o.eq_ignore_ascii_case(&r))
                {
                    out.push(r);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// An agent in a placed stew on `task`: its box started and the stew connected first.
    pub fn agent(
        &self,
        config: &Config,
        id: &str,
        agent: Option<&str>,
        model: Option<&str>,
        account: Option<&str>,
        task: &str,
    ) -> Result<Reply> {
        let choice = agent::choose(config, agent, model, account);
        let argv = agent::command(&choice, task)?;
        let (_, driver) = self.placed_driver(config, id)?;
        let mut warnings = Vec::new();
        let root = driver.root(id)?;
        {
            // starting and connecting are one command at a time; `hc run` is not
            let _busy = self.busy(id, "starting an agent")?;
            progress(&format!("{id}: starting (when stopped) and connecting"));
            warnings.extend(driver.start(id)?);
            Hc.connect(id, &runtime::via(id), &root)?;
        }
        progress(&format!("{id}: starting {}", choice.agent));
        let address = Hc.run(id, &choice.agent, &argv, &root)?;
        Ok(Reply::Started { address, warnings })
    }

    /// Where `argv` (empty: a shell) runs in a placed stew; the client runs it.
    pub fn launch(
        &self,
        config: &Config,
        id: &str,
        argv: &[String],
        no_start: bool,
        tty: bool,
    ) -> Result<Reply> {
        let (_, driver) = self.placed_driver(config, id)?;
        let l = if argv.is_empty() {
            driver.enter(id)?
        } else {
            driver.launch(
                id,
                argv,
                &ExecOpts {
                    no_start,
                    tty,
                    stdin: true,
                },
            )?
        };
        Ok(launch_reply(l))
    }
}

/// What each configured site lists: its stews, each with the site's word for it (bento
/// `up` or `down`, host `up`), or why the site could not be asked.
pub struct Sites(pub Vec<(String, Result<BTreeMap<String, String>>)>);

impl Sites {
    /// The site that lists `id`, and its word for it; an error when two do.
    pub fn find(&self, id: &str) -> Result<Option<(&str, &str)>> {
        let on: Vec<(&str, &str)> = self
            .0
            .iter()
            .filter_map(|(name, listed)| {
                let word = listed.as_ref().ok()?.get(id)?;
                Some((name.as_str(), word.as_str()))
            })
            .collect();
        match on.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            many => Err(fail!(
                "stew {id} has a place on each of {}: take it off all but one by hand",
                many.iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
                    .join(" and ")
            )),
        }
    }

    /// Refuses `what` unless every site answered (it could otherwise place a stew twice).
    pub fn all_answered(&self, what: &str) -> Result<()> {
        let failed: Vec<String> = self
            .0
            .iter()
            .filter_map(|(name, listed)| listed.as_ref().err().map(|e| format!("{name} ({e})")))
            .collect();
        if failed.is_empty() {
            return Ok(());
        }
        Err(Error::Refused(format!(
            "not {what}: site {} can't be asked what it has",
            failed.join(", site ")
        )))
    }

    /// The site a stew is placed on; none only when every site answered.
    pub fn placed(&self, id: &str) -> Result<Option<String>> {
        match self.find(id)? {
            Some((on, _)) => Ok(Some(on.to_string())),
            None => {
                self.all_answered(&format!("sure where stew {id} is"))?;
                Ok(None)
            }
        }
    }
}

impl Hub {
    /// The transcripts checkout, ready (made on first use), if the config names a repo.
    fn transcripts_ready(
        &self,
        config: &Config,
        warnings: &mut Vec<String>,
    ) -> Result<Option<Transcripts>> {
        let Some(remote) = &config.transcripts else {
            return Ok(None);
        };
        let tr = Transcripts::new(self.paths.transcripts(), normalize(remote)?);
        let _lock = self.transcripts.lock().unwrap_or_else(|p| p.into_inner());
        tr.ensure(warnings)?;
        Ok(Some(tr))
    }

    /// The sessions of a site into the checkout, for `down` of `id`: an error when the
    /// export failed, or missed sessions of `id` (or ones it can't tell); what it missed of
    /// other stews' or unassigned sessions is a warning (they stay where they are, the next
    /// export tries again). No transcripts repo configured: a warning.
    fn export_site(
        &self,
        config: &Config,
        driver: &dyn Driver,
        site: &str,
        id: &str,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        let Some(tr) = self.transcripts_ready(config, warnings)? else {
            warnings.push(format!(
                "no transcripts repo (`transcripts:` in {}): sessions are not exported",
                self.paths.config_file().display()
            ));
            return Ok(());
        };
        let full = config.full(site);
        let r = match transcripts::export(&tr, &self.transcripts, driver, &full, false)? {
            Exported::NotRunning => return Err(fail!("the site is not running")),
            Exported::Done(r) => r,
        };
        let (own, others): (Vec<_>, Vec<_>) = r
            .problems
            .into_iter()
            .partition(|p| p.stew.as_deref().is_none_or(|s| s == id));
        for p in others {
            warnings.push(format!("sessions not exported: {p}"));
        }
        if own.is_empty() {
            return Ok(());
        }
        let own: Vec<String> = own.iter().map(ToString::to_string).collect();
        Err(fail!("incomplete: {}", own.join("; ")))
    }

    /// Commits the checkout (`now`, else daily) and pushes what the remote lacks; failures
    /// are warnings (the commits stay, the next run pushes them).
    fn publish(&self, config: &Config, now: bool, warnings: &mut Vec<String>) {
        let Some(Ok(remote)) = config.transcripts.as_deref().map(normalize) else {
            return;
        };
        let tr = Transcripts::new(self.paths.transcripts(), remote);
        let _lock = self.transcripts.lock().unwrap_or_else(|p| p.into_inner());
        if !tr.dir.join(".git").is_dir() {
            return;
        }
        if let Err(e) = tr.commit(now, &id::today()) {
            warnings.push(format!("transcripts not committed: {e}"));
        }
        if let Err(e) = tr.push() {
            warnings.push(format!(
                "transcripts not pushed: {e} (the next export tries again)"
            ));
        }
    }

    /// `stew export`: every site's sessions (a stopped box is skipped, never booted), with
    /// `host_sessions:` the host's own claude sessions, then the daily commit (or one now
    /// with `push`) and the push.
    pub fn export(&self, config: &Config, push: bool) -> Result<Reply> {
        let mut warnings = Vec::new();
        let Some(tr) = self.transcripts_ready(config, &mut warnings)? else {
            return Err(fail!(
                "no transcripts repo: set `transcripts:` in {}",
                self.paths.config_file().display()
            ));
        };
        let mut lines = Vec::new();
        let mut host_sites = Vec::new();
        for (name, site) in config.sites() {
            let driver = driver::for_site(&site, &self.paths, &self.socket);
            if !driver.sandbox() {
                // as the site's own pass sees its dir (`pwd -P`)
                let base = std::fs::canonicalize(driver.base())
                    .map_or_else(|_| driver.base(), |p| p.to_string_lossy().into_owned());
                host_sites.push((config.full(&name), base));
            }
            let full = config.full(&name);
            match transcripts::export(&tr, &self.transcripts, driver.as_ref(), &full, true) {
                Ok(Exported::NotRunning) => lines.push(format!("{name}: not running, skipped")),
                Ok(Exported::Done(r)) => {
                    for p in &r.problems {
                        warnings.push(format!("{name}: {p}"));
                    }
                    lines.push(format!(
                        "{name}: {} session(s), {} file(s) written{}",
                        r.sessions,
                        r.written,
                        if r.problems.is_empty() {
                            ""
                        } else {
                            " (incomplete)"
                        }
                    ));
                }
                Err(e) => {
                    lines.push(format!("{name}: skipped"));
                    warnings.push(format!("{name}: {e}"));
                }
            }
        }
        if let Some(host) = &config.host_sessions {
            let dirs: Vec<_> = host.claude.iter().map(|d| self.paths.expand(d)).collect();
            let machine = config.node();
            match transcripts::export_host(&tr, &self.transcripts, &dirs, &machine, &host_sites) {
                Ok(r) => {
                    for p in &r.problems {
                        warnings.push(format!("host: {p}"));
                    }
                    lines.push(format!(
                        "host {machine}: {} session(s), {} file(s) written",
                        r.sessions, r.written
                    ));
                }
                Err(e) => warnings.push(format!("host {machine}: {e}")),
            }
        }
        self.publish(config, push, &mut warnings);
        Ok(Reply::Exported { lines, warnings })
    }
}

/// The clones `up` makes from a lock: each locked branch that is still on its remote (the
/// branch's head, not the locked commit), else (with a warning) the remote's default; a
/// detached one at its commit. One without a remote is left out, with a warning. Remotes
/// are cloned in their https form (`url::normalize`), whatever the lock says (an scp-style
/// one from a host stew, say): a box has no ssh key, only the token helpers.
fn clones_from(id: &str, lock: &[LockEntry], warnings: &mut Vec<String>) -> Result<Vec<Checkout>> {
    clones_with(id, lock, warnings, ls_remotes)
}

/// `clones_from` with the remotes' branches from `ls`.
fn clones_with(
    id: &str,
    lock: &[LockEntry],
    warnings: &mut Vec<String>,
    ls: impl FnOnce(&[&str]) -> Vec<Result<RemoteRefs>>,
) -> Result<Vec<Checkout>> {
    let drop = |name: &str, err: &dyn std::fmt::Display| {
        fail!("{name}: {err} (to place it without that repo: `stew repo drop {id} {name}`)")
    };
    let mut with = Vec::new();
    for e in lock {
        match &e.remote {
            Some(raw) => with.push((e, normalize(raw).map_err(|err| drop(&e.name, &err))?)),
            None => warnings.push(format!("{}: no remote in the lock, not cloned", e.name)),
        }
    }
    let remotes: Vec<&str> = with.iter().map(|(_, r)| r.as_str()).collect();
    let mut all = Vec::new();
    for ((e, _), refs) in with.iter().zip(ls(&remotes)) {
        all.push(refs.map_err(|err| drop(&e.name, &err))?);
    }
    let mut out = Vec::new();
    for ((e, remote), refs) in with.into_iter().zip(&all) {
        let (branch, commit) = match &e.branch {
            Some(b) if refs.has(b) => (b.clone(), String::new()),
            Some(b) => {
                warnings.push(format!(
                    "{}: branch {b} is gone from {remote}, cloned on its default branch",
                    e.name
                ));
                (String::new(), String::new())
            }
            None => (String::new(), e.commit.clone().unwrap_or_default()),
        };
        out.push(Checkout {
            dir: e.name.clone(),
            remote,
            branch,
            commit,
        });
    }
    check_dirs(&out.iter().map(|c| c.dir.clone()).collect::<Vec<_>>())?;
    Ok(out)
}

/// Clone dirs: plain names, distinct, none of them `notes`.
fn check_dirs(dirs: &[String]) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for d in dirs {
        if d.is_empty() || d.starts_with('.') || d.contains(['/', '\n', '\t']) {
            return Err(fail!("'{d}' can't be a clone's dir"));
        }
        if d == "notes" {
            return Err(fail!(
                "a repo can't be cloned to 'notes' (the stew's notes)"
            ));
        }
        if !seen.insert(d) {
            return Err(fail!("two repos would both be cloned to '{d}'"));
        }
    }
    Ok(())
}

fn launch_reply(l: driver::Launch) -> Reply {
    Reply::Launch {
        argv: l.argv,
        cwd: l.cwd.map(|c| c.to_string_lossy().into_owned()),
        env: l.env,
    }
}

/// Connects a stew to the runtime; a failure is a warning (`stew up` connects again).
fn connect(driver: &dyn Driver, id: &str, warnings: &mut Vec<String>) {
    progress(&format!("{id}: connecting it to the agent runtime (hc)"));
    let res = driver
        .root(id)
        .and_then(|root| Hc.connect(id, &runtime::via(id), &root));
    if let Err(e) = res {
        warnings.push(format!(
            "{id} is not connected to the agent runtime: {e} (`stew up {id}` tries again)"
        ));
    }
}

/// The pushed check for `down`. A finding or a check that can't run refuses (unless
/// `force`: then it is a warning of what is lost). `when` goes into the refusal.
fn verify(
    driver: &dyn Driver,
    id: &str,
    force: bool,
    when: &str,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let check = match inspect::check(driver, id, None) {
        Ok(c) => c,
        Err(e) if force => {
            warnings.push(format!("not verified (--force): {e}"));
            return Ok(());
        }
        Err(e) => {
            return Err(Error::Refused(format!(
                "cannot verify that everything in {id} is pushed{when}, nothing taken down: {e}"
            )));
        }
    };
    for w in check.warnings {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    if !check.findings.is_empty() {
        let list = check.findings.join("\n  ");
        if !force {
            return Err(Error::Refused(format!(
                "not everything in {id} is pushed{when}, nothing taken down (--force loses it):\n  {list}"
            )));
        }
        let lost = format!("lost (--force):\n  {list}");
        if !warnings.contains(&lost) {
            warnings.push(lost);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, remote: Option<&str>, branch: Option<&str>) -> LockEntry {
        LockEntry {
            name: name.into(),
            remote: remote.map(String::from),
            branch: branch.map(String::from),
            commit: Some("abc".into()),
        }
    }

    #[test]
    fn up_clones_the_https_form() {
        let lock = [
            entry(
                "tuna-eval",
                Some("git@gitlab.tuwien.ac.at:future-fit-projekt-tuna/tuna-eval.git"),
                Some("main"),
            ),
            entry("local", Some("/srv/git/local.git"), None),
            entry("loose", None, None),
        ];
        let mut asked = Vec::new();
        let mut warnings = Vec::new();
        let out = clones_with("q3xh", &lock, &mut warnings, |remotes| {
            asked = remotes.iter().map(|r| r.to_string()).collect();
            remotes
                .iter()
                .map(|_| Ok(RemoteRefs::parse("abc\trefs/heads/main\n")))
                .collect()
        })
        .unwrap();
        let https = "https://gitlab.tuwien.ac.at/future-fit-projekt-tuna/tuna-eval";
        assert_eq!(asked, [https, "/srv/git/local.git"]);
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].remote.as_str(), out[0].branch.as_str()),
            (https, "main")
        );
        assert_eq!(
            (out[1].remote.as_str(), out[1].commit.as_str()),
            ("/srv/git/local.git", "abc")
        );
        assert_eq!(warnings, ["loose: no remote in the lock, not cloned"]);
    }

    #[test]
    fn up_refuses_a_lock_remote_that_isnt_a_url() {
        let lock = [entry("x", Some("ftp://host/x"), None)];
        let err = clones_with("q3xh", &lock, &mut vec![], |_| unreachable!())
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.contains("x: not a git remote URL") && err.contains("stew repo drop q3xh x"),
            "{err}"
        );
    }
}
