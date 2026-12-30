//! What the page's buttons do: connects `dnsfix` to the real machine (or to
//! the demo's made-up one) and keeps the page told how it went.

use crate::dnsfix::{self, Adapter, CHOICES, Cmd, Os, Outcome, Plan, Runner, Store};
use crate::parse::Link;
use crate::pinger::{self, Pinger};
use crate::privacy::{self, Gathered};
use crate::state::{Shared, lock, now};
use crate::{audit, dns, ping, platform};
use serde::Serialize;
use std::net::{Ipv4Addr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// The real machine.
pub struct System(pub Os);

impl Runner for System {
    fn read(&self, cmd: &Cmd) -> Result<String, String> {
        let args: Vec<&str> = cmd.args.iter().map(String::as_str).collect();
        platform::run(&cmd.program, &args).ok_or_else(|| format!("`{}` could not be read from.", cmd.program))
    }

    fn admin(&self, cmd: &Cmd) -> Result<(), String> {
        // A test must never be able to raise a prompt or change this machine.
        if cfg!(test) {
            return Err("admin commands are disabled in tests".into());
        }
        let cmd = dnsfix::launcher(self.0, cmd)?;
        let status = std::process::Command::new(&cmd.program)
            .args(&cmd.args)
            .status()
            .map_err(|e| format!("could not start {}: {e}", cmd.program))?;
        if status.success() { Ok(()) } else { Err("the admin prompt was refused, or the command failed.".into()) }
    }

    fn resolves(&self, name: &str) -> bool {
        (name, 443).to_socket_addrs().is_ok_and(|mut a| a.next().is_some())
    }

    fn answers(&self, server: Ipv4Addr) -> bool {
        (0..2).any(|_| {
            dns::ask((server, 53).into(), "example.com", dns::A, Duration::from_secs(2)).is_some_and(|r| r.0.rcode == 0)
        })
    }
}

/// The DNS part of the page.
#[derive(Debug, Clone, Default, Serialize)]
pub struct View {
    /// Empty if this computer's DNS can be changed here, else why not.
    pub why_not: String,
    pub choices: Vec<ChoiceView>,
    pub record: Option<RecordView>,
    pub busy: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChoiceView {
    pub id: &'static str,
    pub name: &'static str,
    pub servers: String,
    pub note: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordView {
    pub at: u64,
    pub adapter: String,
    pub before: String,
    pub after: String,
}

type CurrentLink = Box<dyn Fn() -> Option<Link> + Send + Sync>;
/// Reads this computer for the privacy view, reporting its progress.
pub type Audit = Box<dyn Fn(&dyn Fn(&str)) -> Gathered + Send + Sync>;

pub struct Fixer {
    os: Os,
    run: Box<dyn Runner>,
    store: Store,
    link: CurrentLink,
    supported: Result<(), &'static str>,
    /// Only a page opened with this can ask for changes.
    pub key: String,
    busy: AtomicBool,
    /// The last plan shown: the choice and the adapter as it then was.
    planned: Mutex<Option<(String, Adapter)>>,
    audit: Audit,
    auditing: AtomicBool,
    pinger: Arc<Pinger>,
}

/// 128 bits from the standard library's randomly keyed hasher, which the OS
/// seeds. It saves a dependency on a random number crate.
pub fn new_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", part(), part())
}

impl Fixer {
    pub fn new(
        os: Os,
        run: Box<dyn Runner>,
        store: Store,
        link: CurrentLink,
        supported: Result<(), &'static str>,
        key: String,
    ) -> Fixer {
        Fixer {
            os,
            run,
            store,
            link,
            supported,
            key,
            busy: AtomicBool::new(false),
            planned: Mutex::new(None),
            audit: Box::new(|_| Gathered::default()),
            auditing: AtomicBool::new(false),
            pinger: Arc::new(Pinger::new(Box::new(|_, _| None), Duration::from_secs(1))),
        }
    }

    pub fn with_probe(mut self, probe: pinger::Probe) -> Fixer {
        self.pinger = Arc::new(Pinger::new(probe, Duration::from_secs(1)));
        self
    }

    /// Ping one device the user picked or typed.
    pub fn ping(&self, app: &Shared, target: &str) -> Result<(), &'static str> {
        let link = lock(app).network.as_ref().and_then(|n| Some((n.address.parse().ok()?, n.prefix)));
        self.pinger.start(app, pinger::allowed(target, link)?);
        Ok(())
    }

    pub fn with_audit(mut self, audit: Audit) -> Fixer {
        self.audit = audit;
        self
    }

    /// Run the privacy check once, in the background. It changes nothing.
    pub fn check_privacy(self: &Arc<Self>, app: &Shared) -> Result<(), String> {
        if self.auditing.swap(true, Ordering::SeqCst) {
            return Err("The check is already running.".into());
        }
        lock(app).privacy.progress = Some("Starting...".into());
        let (fixer, app) = (self.clone(), app.clone());
        thread::spawn(move || {
            let gathered = (fixer.audit)(&|m| lock(&app).privacy.progress = Some(m.into()));
            let report = privacy::assess(&gathered);
            let mut a = lock(&app);
            a.privacy.at = Some(now());
            a.privacy.report = Some(report);
            a.privacy.progress = None;
            fixer.auditing.store(false, Ordering::SeqCst);
        });
        Ok(())
    }

    pub fn real(want: Option<Ipv4Addr>, key: String) -> Fixer {
        let os = Os::current();
        let mut supported = dnsfix::live_support();
        let store = Store::standard().unwrap_or_else(|| {
            supported = Err("There is no folder to keep the undo record in, so nothing will be changed.");
            Store::Memory(Mutex::new(None))
        });
        Fixer::new(os, Box::new(System(os)), store, Box::new(move || platform::link(want)), supported, key)
            .with_audit(Box::new(move |progress| audit::gather(platform::link(want), progress)))
            .with_probe(Box::new(|target, _| ping::ping(target, Duration::from_millis(900))))
    }

    /// Put the fixed facts and any earlier change on the page.
    pub fn publish(&self, app: &Shared, message: Option<String>) {
        let (record, problem) = match self.store.load() {
            Ok(r) => (r, None),
            Err(why) => (None, Some(why)),
        };
        let view = View {
            why_not: self.supported.err().unwrap_or("").into(),
            choices: CHOICES
                .iter()
                .map(|c| ChoiceView {
                    id: c.id,
                    name: c.name,
                    servers: format!("{}, {}", c.servers[0], c.servers[1]),
                    note: c.note,
                })
                .collect(),
            record: record.map(|r| RecordView {
                at: r.at,
                adapter: r.before.label.clone(),
                before: dnsfix::describe(&r.before.manual),
                after: r.after.iter().map(Ipv4Addr::to_string).collect::<Vec<_>>().join(", "),
            }),
            busy: self.busy.load(Ordering::SeqCst),
            message: message.or(problem),
        };
        lock(app).fix = view;
    }

    /// What choosing `id` would do. Only reads.
    pub fn plan(&self, id: &str) -> Result<Plan, String> {
        self.supported?;
        if self.busy.load(Ordering::SeqCst) {
            return Err("A change is already under way.".into());
        }
        let choice = CHOICES.iter().find(|c| c.id == id).ok_or("Unknown choice.")?;
        let link = (self.link)().ok_or("There is no connection to change.")?;
        let (adapter, plan) = dnsfix::plan(self.run.as_ref(), self.os, &link, &choice.servers)?;
        *self.planned.lock().unwrap_or_else(|p| p.into_inner()) = Some((id.into(), adapter));
        Ok(plan)
    }

    fn start(
        self: &Arc<Self>,
        app: &Shared,
        work: impl FnOnce(&Fixer, &dyn Fn(&str)) -> String + Send + 'static,
    ) -> Result<(), String> {
        self.supported?;
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err("A change is already under way.".into());
        }
        let (fixer, app) = (self.clone(), app.clone());
        thread::spawn(move || {
            let message = work(&fixer, &|m| fixer.publish(&app, Some(m.into())));
            fixer.busy.store(false, Ordering::SeqCst);
            lock(&app).forget_dns();
            fixer.publish(&app, Some(message));
        });
        Ok(())
    }

    /// Carry out the plan that was just shown for `id`.
    pub fn apply(self: &Arc<Self>, app: &Shared, id: &str) -> Result<(), String> {
        let planned = self.planned.lock().unwrap_or_else(|p| p.into_inner()).take();
        let Some((_, adapter)) = planned.filter(|p| p.0 == id) else {
            return Err("Look at what would change first.".into());
        };
        let choice = CHOICES.iter().find(|c| c.id == id).ok_or("Unknown choice.")?;
        self.start(app, move |f, progress| {
            match dnsfix::apply(f.run.as_ref(), &f.store, &adapter, &choice.servers, now(), progress) {
                Outcome::Applied => format!("Done: {} is in use and names are being found.", choice.name),
                Outcome::NotApplied(why) => why,
                Outcome::RolledBack(why) => format!("{why} The old settings are back."),
                Outcome::Stuck(why) => format!("{why} Press Undo to try again."),
            }
        })
    }

    pub fn undo(self: &Arc<Self>, app: &Shared) -> Result<(), String> {
        self.start(app, |f, progress| {
            progress("Putting the old settings back. The system may ask you.");
            match dnsfix::undo(f.run.as_ref(), &f.store) {
                Ok(()) => "Undone: the old settings are back.".into(),
                Err(why) => format!("Not undone: {why}"),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_runner_cannot_change_anything_in_a_test() {
        let cmd = Cmd::new("powershell", &["-Command", "exit 0"]);
        assert!(System(Os::Windows).admin(&cmd).unwrap_err().contains("disabled in tests"));
    }

    /// Reads this computer's real adapter, to check the reader against what
    /// Windows really prints. It only reads and prints nothing about it.
    /// `cargo test -- --ignored`
    #[cfg(windows)]
    #[test]
    #[ignore = "needs a connected network adapter"]
    fn reads_the_real_adapter() {
        let fixer = Fixer::real(None, "k".into());
        let plan = fixer.plan("cloudflare").unwrap_or_else(|why| panic!("{why}"));
        assert!(plan.command.contains("-ServerAddresses ('1.1.1.1','1.0.0.1')"));
        assert!(plan.undo_command.contains("-ResetServerAddresses") || plan.undo_command.contains("-ServerAddresses"));
    }

    #[test]
    fn keys_differ_and_nothing_is_applied_unseen() {
        let (a, b) = (new_key(), new_key());
        assert!(a.len() == 32 && a != b);
        let fixer = Arc::new(crate::demo::fixer(Arc::default(), a));
        assert!(fixer.apply(&Shared::default(), "cloudflare").is_err(), "no plan was shown");
        fixer.plan("cloudflare").unwrap();
        assert!(fixer.apply(&Shared::default(), "google").is_err(), "a different choice was shown");
    }
}
