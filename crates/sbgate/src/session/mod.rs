//! A prompt on an engine, live - its workers' changes told as
//! they happen, their logs and dashboards followed

mod actions;
mod care;
mod channels;
mod contract;
mod dashboard;
mod editor;
mod live;
mod manage;
mod packages;
mod prompt;
mod screen;
mod settings;
mod socket;
mod system;
mod terminal;
mod values;
mod versions;

use std::collections::{HashMap, HashSet};
use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use clap::builder::PossibleValue;
use clap::error::ErrorKind;
use clap::{Parser, ValueEnum};
use crossterm::cursor::MoveTo;
use crossterm::execute;
use crossterm::terminal::{Clear, ClearType};
use jiff::Timestamp;
use serde_json::{Value, json};
use ureq::http::Method;

use crate::cli::Cli;
use crate::signin::{self, SignedIn};
use care::Care;
use live::Live;
use prompt::{
    Assistant, DashboardDo, Do, Held, Installed, Line, LogDo, LogOf, Of, Other, WorkerDo,
};
use sbcommon::api::{
    Api, Does, SIGN_IN_PREFIX, TOKEN_PREFIX, encode, engine_address, list_of, names_an_engine,
    wait_for,
};
use sbcommon::args::{Control, Level, LogPick, Which};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::logs::{line_of, start_of};
use sbcommon::look;
use sbcommon::output::{Out, changed, clean, short, text};
use sbcommon::pace::paced;
use sbcommon::update::Updates;
use sbcommon::workers::{RUNNING, Reach, begin_and_watch, chosen, find, tell};
use socket::{Asker, News, Socket};

/// How many times a password is asked for
const TRIES: usize = 3;

/// Ctrl-C while a command runs: it ends, the connection stays
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

#[derive(Clone)]
pub struct Session {
    out: Out,
    api: Api,
    asker: Asker,
    live: Live,
    /// Its address, as a person tells it
    name: String,
    /// A person types, who can be asked
    person: bool,
    /// The sign-in to Console, for a host of its
    console: Option<Arc<SignedIn>>,
    /// The log followed beside the command line
    follows: Arc<Mutex<Option<Beside>>>,
    updates: Arc<Updates>,
}

/// A log followed while one goes on typing
struct Beside {
    name: String,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// How a line that was typed ended
struct Taken {
    /// Why the connection cannot go on, if it cannot
    ended: Result<Then>,
    exit: Exit,
    /// Not where a secret may be in it
    kept: bool,
}

/// An engine signed in to
struct Opened {
    api: Api,
    user: Value,
    name: String,
    console: Option<Arc<SignedIn>>,
}

/// What is not to be left behind, however the program ends
static LEFT: Mutex<Option<Arc<SignedIn>>> = Mutex::new(None);

fn leave() -> Result<()> {
    let left = LEFT.lock().unwrap_or_else(|e| e.into_inner()).take();
    left.map_or(Ok(()), |console| console.leave())
}

fn end_now(code: i32) -> ! {
    terminal::restore();
    let _ = leave();
    std::process::exit(code);
}

/// Ended from outside: the terminal closed, or told to
#[cfg(unix)]
fn heed_signals() {
    use signal_hook::consts::{SIGHUP, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGHUP, SIGTERM]) else {
        return;
    };
    std::thread::spawn(move || {
        if let Some(signal) = signals.forever().next() {
            end_now(128 + signal);
        }
    });
}

#[cfg(not(unix))]
fn heed_signals() {}

/// This machine's own engine, with a user of its own
fn open_here(out: &Out, args: &Cli) -> Result<Opened> {
    let base = engine_address(&args.host)?;
    let name = base
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_owned();
    let user = user_of(args, &name)?;
    let hinted = |mut e: Failure| {
        if e.exit == Exit::NotReached && !base.starts_with("https") {
            e.message += &format!(". An engine speaks https by default: https://{name}");
        }
        e
    };
    contract::check(&Api::signed_out(base.clone()), &name).map_err(hinted)?;
    let sign_in = |password: &str| Api::sign_in(base.clone(), &user, password).map_err(hinted);
    let (api, user) = if args.stdin {
        sign_in(&password_given()?)?
    } else {
        ask_until(|| password_typed(&user), sign_in, |e| out.failure(e))?
    };
    Ok(Opened {
        api,
        user,
        name,
        console: None,
    })
}

/// A host of Console's, with one's sign-in there: what one may do on it is
/// Console's to tell the host
fn open_there(out: &Out, args: &Cli) -> Result<Opened> {
    /* Before a line is read: a password piped would be taken for a command */
    if args.user.is_some() {
        return Err(Failure::usage(
            "--user is for this machine's own engine: a host of Console's is reached with the \
             sign-in to Console (sbgate login), and no password",
        ));
    }
    if !args.stdin && !io::stdin().is_terminal() {
        return Err(Failure::usage(
            "No one is there to type: --stdin reads the commands from standard input",
        ));
    }
    let (api, name, console) = crate::hosts::reach(out, &args.host)?;
    let user = contract::greeted(&api, &name)?;
    Ok(Opened {
        api,
        user,
        name,
        console: Some(console),
    })
}

pub fn run(out: Out, args: &Cli, updates: Arc<Updates>) -> Result<Exit> {
    let Opened {
        api,
        user,
        name,
        console,
    } = if names_an_engine(&args.host) {
        open_here(&out, args)?
    } else {
        open_there(&out, args)?
    };

    let _ = ctrlc::set_handler(|| {
        /* Asked twice, with the first one not heeded: it hangs */
        if INTERRUPTED.swap(true, Ordering::Relaxed) {
            end_now(130);
        }
    });
    if let Some(console) = &console {
        *LEFT.lock().unwrap_or_else(|e| e.into_inner()) = Some(console.clone());
        console.watch();
        heed_signals();
    }

    let live = Live::new(out);
    let asker: Arc<OnceLock<Asker>> = Arc::default();
    let socket = Socket::open(api.clone(), {
        let (live, asker) = (live.clone(), asker.clone());
        move |news| live.heed(news, asker.get())
    });
    let opened = socket.and_then(|socket| {
        let _ = asker.set(socket.asker());
        live.listen(&socket.asker())?;
        Ok(socket)
    });
    let ended = match opened {
        Ok(socket) => {
            let session = Session {
                out,
                asker: socket.asker(),
                live,
                name,
                api,
                person: !args.stdin && io::stdin().is_terminal(),
                console,
                follows: Arc::default(),
                updates,
            };
            session.greet(&user);
            session.updates.tell(&out);
            let exit = session.prompt();
            drop(socket);
            session.sign_out();
            if let Err(e) = leave() {
                session.out.failure(&e);
            }
            return exit;
        }
        Err(e) => e,
    };
    sign_out(&api);
    Err(ended)
}

fn user_of(args: &Cli, name: &str) -> Result<String> {
    if args.stdin {
        return args.user.clone().ok_or_else(|| {
            Failure::usage("--stdin needs --user <name>: who signs in with the password it reads")
        });
    }
    if !io::stdin().is_terminal() {
        return Err(Failure::usage(
            "No one is there to sign in: --user <name> --stdin reads the password from standard input",
        ));
    }
    let user = match &args.user {
        Some(user) => user.clone(),
        None => {
            let mut err = io::stderr();
            let _ = write!(err, "User on {name}: ");
            let _ = err.flush();
            let mut user = String::new();
            let _ = io::stdin().read_line(&mut user);
            user.trim().to_owned()
        }
    };
    if user.is_empty() {
        return Err(Failure::usage("No user told"));
    }
    Ok(user)
}

fn password_given() -> Result<String> {
    let mut password = String::new();
    io::stdin()
        .read_line(&mut password)
        .map_err(|e| Failure::usage(format!("Standard input was not read: {e}")))?;
    Ok(password.trim_end_matches(['\r', '\n']).to_owned())
}

/// Each character as a `*`: one sees that it was typed, or pasted
fn password_typed(user: &str) -> Result<String> {
    let stars = rpassword::ConfigBuilder::new()
        .password_feedback_mask('*')
        .build();
    rpassword::prompt_password_with_config(format!("Password of {}: ", clean(user)), stars)
        .map_err(|e| Failure::usage(format!("The password was not read: {e}")))
}

/// Asked again when it is not taken. One left empty is not sent, as a wrong
/// one may count against the user
fn ask_until<T>(
    mut ask: impl FnMut() -> Result<String>,
    sign_in: impl Fn(&str) -> Result<T>,
    tell: impl Fn(&Failure),
) -> Result<T> {
    let mut left = TRIES;
    loop {
        left -= 1;
        let password = ask()?;
        let failure = if password.is_empty() {
            Failure::new(Exit::NoToken, "No password was typed")
        } else {
            match sign_in(&password) {
                Err(e) if e.status == Some(401) => e,
                ended => return ended,
            }
        };
        if left == 0 {
            return Err(failure);
        }
        tell(&failure);
    }
}

fn sign_out(api: &Api) {
    /* What the gate gave is kept nowhere, and the engine keeps no session */
    if api.is_through_gate() {
        return;
    }
    /* Not to be waited for: it ends by itself in the end */
    let _ = api.call(Does::Read, Method::POST, "/auth/logout", &[], None);
}

/// What a command ended the prompt with, if it did
enum Then {
    GoOn,
    Leave,
}

impl Session {
    fn sign_out(&self) {
        sign_out(&self.api);
    }

    fn greet(&self, user: &Value) {
        let workers = self.live.workers();
        let run = workers
            .iter()
            .filter(|w| RUNNING.contains(&text(w, "status").as_str()))
            .count();
        self.out.note(&format!(
            "Connected to {} as {}. Workers: {}, running: {run}\n\
             \"help\" lists the commands, Tab completes them. \"exit\" ends the connection.",
            self.name,
            text(user, "username"),
            workers.len(),
        ));
    }

    fn prompt(&self) -> Result<Exit> {
        if self.person && terminal::can() {
            return self.on_screen();
        }
        /* For a program: the worst of its commands' ends */
        let mut exit = Exit::Done;
        loop {
            INTERRUPTED.store(false, Ordering::Relaxed);
            if self.person {
                let mut err = io::stderr();
                let _ = write!(err, "{}> ", self.name);
                let _ = err.flush();
            }
            /* Not held on to: a command may ask something */
            let mut line = String::new();
            let read = io::stdin().read_line(&mut line);
            if read.map_err(|e| Failure::failed(format!("The prompt ended: {e}")))? == 0 {
                break;
            }
            let taken = self.take(line.trim_end_matches(['\r', '\n']));
            exit = exit.max(taken.exit);
            if matches!(taken.ended?, Then::Leave) {
                break;
            }
        }
        Ok(if self.person { Exit::Done } else { exit })
    }

    /// Names asked for at the first Tab that needs them, and again once a
    /// command has run
    fn assistant(&self) -> Assistant {
        let packages: Arc<Mutex<Option<Vec<Installed>>>> = Arc::default();
        let installed = {
            let (api, link, kept) = (self.api.clone(), self.live.clone(), packages.clone());
            move || {
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                if kept.is_none() && link.connected() {
                    *kept = manage::installed(&api).ok();
                }
                kept.clone().unwrap_or_default()
            }
        };
        let named: Arc<Mutex<HashMap<Of, Vec<Other>>>> = Arc::default();
        let others = {
            let (api, link, kept) = (self.api.clone(), self.live.clone(), named.clone());
            move |of: Of| {
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                if !kept.contains_key(&of) && link.connected() {
                    let names = match &of {
                        Of::Channels(said) => find(&link.workers(), said)
                            .map(|w| channels::names(&api, &text(&w, "id")))
                            .unwrap_or_default(),
                        Of::Variables | Of::Secrets => values::names(&api, &of),
                        Of::Versions => versions::names(&api),
                        Of::Facet(of) => {
                            let found = packages::facets(&api, of);
                            found.into_iter().map(Other::named).collect()
                        }
                        Of::Settings => settings::names(&api),
                    };
                    kept.insert(of.clone(), names);
                }
                kept.get(&of).cloned().unwrap_or_default()
            }
        };
        let live = self.live.clone();
        Assistant {
            commands: prompt::commands(),
            workers: Box::new(move || live.named()),
            packages: Box::new(installed),
            others: Box::new(others),
            forgets: Box::new(move || {
                *packages.lock().unwrap_or_else(|e| e.into_inner()) = None;
                named.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }),
            color: look::on_stdout(),
        }
    }

    /// Does what a line says, and tells what went wrong with it
    fn take(&self, line: &str) -> Taken {
        let goes_on = |exit, kept| Taken {
            ended: Ok(Then::GoOn),
            exit,
            kept,
        };
        if line.trim().is_empty() {
            return goes_on(Exit::Done, false);
        }
        /* A token is not kept, not even in this run's history */
        if line.contains(TOKEN_PREFIX) || line.contains(SIGN_IN_PREFIX) {
            self.out
                .note("No access token is typed here. Revoke that one in Console");
            return goes_on(Exit::Done, false);
        }
        if let Some(console) = &self.console {
            console.used();
        }
        /* Another version of the engine may have come back */
        if self.live.came_again()
            && let Err(e) = contract::check(&self.api, &self.name)
            && e.exit != Exit::NotReached
        {
            return Taken {
                exit: e.exit,
                ended: Err(e),
                kept: false,
            };
        }
        let ended = self.obey(line);
        /* No secret is kept, not even in this run's history */
        let typed = |e: &Failure| e.code.as_deref() == Some(sbcommon::settings::SECRET_TYPED);
        let kept = !prompt::split(line).is_ok_and(|words| prompt::tells_a_secret(&words))
            && !ended.as_ref().is_err_and(typed);
        changed();
        match ended {
            Ok((then, exit)) => Taken {
                ended: Ok(then),
                exit,
                kept,
            },
            Err(e) => {
                self.out.failure(&e);
                goes_on(e.exit, kept)
            }
        }
    }

    fn obey(&self, line: &str) -> Result<(Then, Exit)> {
        let words = prompt::split(line).map_err(Failure::usage)?;
        let line = match Line::try_parse_from(&words) {
            Ok(line) => line,
            Err(e) => {
                let exit = match e.kind() {
                    ErrorKind::DisplayHelp => Exit::Done,
                    /* An object alone: what can be done to it */
                    ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => Exit::Usage,
                    _ => return Err(Failure::usage(prompt::wrong(&e, &words))),
                };
                self.out.help(&e.render());
                return Ok((Then::GoOn, exit));
            }
        };
        let exit = match line.command {
            Do::Worker { action } => match action {
                WorkerDo::List => self.workers(),
                WorkerDo::Show { worker } => self.show(&worker)?,
                WorkerDo::Start(which) => self.control(Control::Start, &which)?,
                WorkerDo::Stop(which) => self.control(Control::Stop, &which)?,
                WorkerDo::Restart(which) => self.control(Control::Restart, &which)?,
                WorkerDo::Create { file } => self.create(&file)?,
                WorkerDo::Delete { worker } => self.delete(&worker)?,
                WorkerDo::Autostart { worker, turn } => self.autostart(&worker, turn)?,
                WorkerDo::Set {
                    worker,
                    what,
                    value,
                } => self.set_own(&worker, what, &value)?,
                WorkerDo::ApplyLimits { worker } => self.apply_limits(&worker)?,
                WorkerDo::Install(which) => self.care(Care::Install, &which)?,
                WorkerDo::Reinstall(which) => self.care(Care::Reinstall, &which)?,
                WorkerDo::Update(which) => self.care(Care::Update, &which)?,
                WorkerDo::Migrate(which) => self.care(Care::Migrate, &which)?,
            },
            Do::Log { action } => match action {
                LogDo::Show(args) => self.log(&args, false, &interrupted)?,
                LogDo::Follow(args) => self.follow(args)?,
                LogDo::Clear(args) => self.clear_log(&args)?,
            },
            Do::Channel { action } => self.channel(action)?,
            Do::Profile { action } => self.profile(action)?,
            Do::Package { action } => self.package(action)?,
            Do::Variable { action } => self.variable(action)?,
            Do::Secret { action } => self.secret(action)?,
            Do::Setting { action } => self.setting(action)?,
            Do::System { action } => self.system(action)?,
            Do::Version { action } => self.version(action)?,
            Do::Dashboard { action } => {
                let (worker, once) = match action {
                    DashboardDo::Show { worker } => (worker, true),
                    DashboardDo::Follow { worker } => (worker, false),
                };
                dashboard::run(self, &self.find(&worker)?, once)?
            }
            Do::Action { action } => self.action(action)?,
            Do::Awake { time } => self.awake(time)?,
            Do::Login => self.login()?,
            Do::Help { command } => self.help(&command)?,
            Do::Clear => {
                if let Some(terminal) = terminal::now() {
                    let _ = terminal.clear();
                } else if io::stdout().is_terminal() {
                    let _ = execute!(io::stdout(), Clear(ClearType::All), MoveTo(0, 0));
                }
                Exit::Done
            }
            Do::Exit => return Ok((Then::Leave, Exit::Done)),
        };
        Ok((Then::GoOn, exit))
    }

    fn console(&self) -> Result<&Arc<SignedIn>> {
        self.console.as_ref().ok_or_else(|| {
            Failure::usage("For a host of Console's: here an engine's own user is signed in")
        })
    }

    fn awake(&self, time: Option<Held>) -> Result<Exit> {
        let console = self.console()?;
        match time {
            None => {}
            Some(Held::Off) => console.let_sleep()?,
            Some(Held::Minutes(minutes)) => {
                console.hold_awake(&self.out, minutes, interrupted)?;
            }
        }
        self.out.tell(&match console.awake() {
            Some(until) => format!(
                "The sign-in is held until {}, or until this sbgate is left",
                signin::shown(&self.out, until)
            ),
            None => format!("The sign-in ends {}", console.without_use()),
        });
        Ok(Exit::Done)
    }

    /// Another user may have signed in, who is given another host, or none
    fn login(&self) -> Result<Exit> {
        let console = self.console()?;
        let known = self.api.cookie();
        console.login(&self.out, interrupted)?;
        self.api.renew(&known)?;
        let user = contract::greeted(&self.api, &self.name)?;
        self.asker.open_again();
        self.out.tell(&format!(
            "Goes on with {} as {}",
            self.name,
            text(&user, "username")
        ));
        Ok(Exit::Done)
    }

    fn help(&self, command: &[String]) -> Result<Exit> {
        if command.is_empty() {
            self.out.row(&prompt::overview());
            return Ok(Exit::Done);
        }
        let mut all = prompt::commands();
        let mut found = &mut all;
        for name in command {
            found = found.find_subcommand_mut(name).ok_or_else(|| {
                let said = command.join(" ");
                Failure::usage(format!("No command \"{said}\": \"help\" lists them"))
            })?;
        }
        self.out.help(&found.render_help());
        Ok(Exit::Done)
    }

    fn find(&self, said: &str) -> Result<Value> {
        find(&self.live.workers(), said)
    }

    fn workers(&self) -> Exit {
        if !self.live.connected() {
            self.out.note("Not connected: as it was last");
        }
        let workers = self.live.workers();
        if self.out.json {
            self.out.json(&Value::Array(workers));
            return Exit::Done;
        }
        if workers.is_empty() {
            self.out.line("No workers");
            return Exit::Done;
        }
        let rows: Vec<Vec<String>> = workers
            .iter()
            .map(|w| {
                /* What it does now, in its own words; else what is wrong */
                let now: Vec<_> = [text(&w["glance"], "text"), text(&w["activity"], "text")]
                    .into_iter()
                    .filter(|t| !t.is_empty())
                    .collect();
                let runs = RUNNING.contains(&text(w, "status").as_str());
                let now = if runs && !now.is_empty() {
                    now.join(" · ")
                } else {
                    short(&sbcommon::workers::problem_of(w), 60)
                };
                vec![
                    text(w, "displayName"),
                    text(w, "status"),
                    now,
                    text(w, "id"),
                ]
            })
            .collect();
        self.out.table(&["NAME", "STATE", "NOW", "ID"], &rows);
        Exit::Done
    }

    fn show(&self, said: &str) -> Result<Exit> {
        let w = self.find(said)?;
        tell(&self.out, &self.one(&text(&w, "id"))?);
        Ok(Exit::Done)
    }

    fn apply_limits(&self, said: &str) -> Result<Exit> {
        let w = self.find(said)?;
        let (id, name) = (text(&w, "id"), sbcommon::workers::name_of(&w));
        if !RUNNING.contains(&text(&self.one(&id)?, "status").as_str()) {
            return Err(Failure::failed(format!(
                "{name} does not run: it starts with its limits as they are set"
            )));
        }
        let path = format!("/worker@{}/resources/apply", encode(&id));
        let mut answer = self
            .api
            .call(Does::Change, Method::POST, &path, &[], None)?;
        let now = answer["payload"].take();
        /* As they are now, not as they were read last */
        let left = sbcommon::workers::limits_of(&now);
        if self.out.json {
            self.out.json(&now);
        }
        if !left.is_empty() {
            return Err(Failure::failed(format!(
                "{name}: not all was given back, still {left}"
            )));
        }
        self.out.tell(&format!(
            "{name}: its priority and limits are as they are set"
        ));
        Ok(Exit::Done)
    }

    fn one(&self, id: &str) -> Result<Value> {
        let mut answer = self.api.get(&format!("/worker@{}", encode(id)))?;
        Ok(answer["payload"].take())
    }

    fn control(&self, action: Control, which: &Which) -> Result<Exit> {
        let workers = list_of(self.api.get("/workers")?)?;
        let ask = |question: &str| self.confirm(question);
        let Some(these) = chosen(&self.out, workers, action, which, &self.name, &ask)? else {
            return Ok(Exit::Failed);
        };
        self.live.quiet(&these);
        let (exit, last) = if action == Control::Restart {
            self.restart(&these, which.no_wait)
        } else {
            begin_and_watch(&self.out, self, action, &these, which.no_wait)
        };
        self.live.loud(&last);
        if self.out.json {
            self.out.json(&Value::Array(last));
        }
        Ok(exit)
    }

    fn wait_for<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&Api) -> Result<T> + Send + 'static,
    ) -> Result<Option<T>> {
        wait_for(&self.api, interrupted, ask)
    }

    fn confirm(&self, question: &str) -> Result<bool> {
        self.out.confirm(question)
    }

    /// An engine knows no restart: a stop that is waited for, then a start
    fn restart(&self, these: &[Value], no_wait: bool) -> (Exit, Vec<Value>) {
        let (run, rest): (Vec<Value>, Vec<Value>) = these
            .iter()
            .cloned()
            .partition(|w| RUNNING.contains(&text(w, "status").as_str()));
        let (stopped, mut last) = begin_and_watch(&self.out, self, Control::Stop, &run, false);
        let is_stopped = |w: &Value| !RUNNING.contains(&text(w, "status").as_str());
        let (mut ready, left): (Vec<Value>, Vec<Value>) = last
            .drain(..)
            .partition(|w| is_stopped(w) && text(w, "status") != "stopping");
        ready.extend(rest);
        if interrupted() {
            if !ready.is_empty() {
                self.out.note("Stopped, and not started again");
            }
            ready.extend(left);
            return (Exit::Failed, ready);
        }
        let (started, mut ended) =
            begin_and_watch(&self.out, self, Control::Start, &ready, no_wait);
        ended.extend(left);
        (stopped.max(started), ended)
    }

    /// Where the command line stays, one goes on typing while the log comes
    fn follow(&self, args: LogOf) -> Result<Exit> {
        if !terminal::is_on() {
            return self.log(&args, true, &interrupted);
        }
        let mut name = match &args.worker {
            Some(worker) => sbcommon::workers::name_of(&self.find(worker)?),
            None => "SyncBridge's own log".into(),
        };
        if let Some(channel) = &args.channel {
            name += &format!(" ({channel})");
        }
        /* One at a time: the lines do not tell whose they are */
        self.follow_no_more();
        let stop = Arc::new(AtomicBool::new(false));
        let (session, stopped) = (self.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let stopped = || stopped.load(Ordering::Relaxed);
            if let Err(e) = session.log(&args, true, &stopped) {
                session.out.failure(&e);
            }
        });
        *self.beside() = Some(Beside { name, stop, thread });
        Ok(Exit::Done)
    }

    fn beside(&self) -> MutexGuard<'_, Option<Beside>> {
        self.follows.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whose log is followed beside the command line
    fn followed(&self) -> Option<String> {
        let beside = self.beside();
        let goes_on = beside.as_ref().filter(|b| !b.thread.is_finished());
        goes_on.map(|b| b.name.clone())
    }

    /// Whether one was
    fn follow_no_more(&self) -> bool {
        let Some(beside) = self.beside().take() else {
            return false;
        };
        beside.stop.store(true, Ordering::Relaxed);
        /* It asks the engine for no more of it as it ends, before another
         * may be asked for */
        let until = Instant::now() + Duration::from_secs(1);
        let was = !beside.thread.is_finished();
        while !beside.thread.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        was
    }

    fn log(&self, args: &LogOf, follow: bool, stopped: &dyn Fn() -> bool) -> Result<Exit> {
        let source = match &args.worker {
            Some(worker) => {
                let id = text(&self.find(worker)?, "id");
                match args.channel.as_deref() {
                    None | Some("console") => Source::Worker(id),
                    Some(channel) => Source::Channel(id, channel.into()),
                }
            }
            None => Source::System,
        };
        let pick = &args.pick;
        let start = start_of(pick)?;
        let news = self.live.follow();
        let mut log = Follow {
            session: self,
            pick,
            way: args.direction.and_then(|w| w.to_possible_value()),
            component: args.component.as_deref(),
            source: source.clone(),
            from: start.as_deref().and_then(|s| s.parse().ok()),
            shown: HashMap::new(),
            at_once: HashSet::new(),
            last: None,
            stopped,
        };
        log.history(start.as_deref(), pick.lines as usize)?;
        if !follow {
            return Ok(Exit::Done);
        }
        if let Err(e) = log.listen() {
            self.out.failure(&e);
        }
        if !self.out.json && !terminal::is_on() {
            self.out.note("Following: Ctrl-C goes back to the prompt");
        }
        while !stopped() {
            match news.recv_timeout(Duration::from_millis(100)) {
                Ok(News::Event(name, record)) if source.tells(&name, &record) => {
                    log.live(&record);
                }
                /* What was written meanwhile, then what comes */
                Ok(News::Again) => {
                    if let Err(e) = log.catch_up() {
                        self.out.failure(&e);
                    }
                }
                Ok(News::Refused(_)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            }
        }
        self.asker
            .ask_then(source.named("unlisten-logs"), source.args(), |_| {});
        Ok(Exit::Done)
    }
}

impl Reach for Session {
    fn ask(&self, worker: &Value, word: &str) -> Result<Value> {
        let path = format!("/worker@{}/{word}", encode(&text(worker, "id")));
        let mut answer = self.api.call(Does::Change, Method::GET, &path, &[], None)?;
        Ok(answer["payload"].take())
    }

    fn look(&self, ids: &[&str]) -> Result<Vec<Value>> {
        match ids {
            [one] => Ok(vec![self.one(one)?]),
            _ => list_of(self.api.get("/workers")?),
        }
    }

    fn rest(&self, time: Duration) -> bool {
        let until = Instant::now() + paced(time);
        while Instant::now() < until {
            if interrupted() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        !interrupted()
    }
}

/// Whose log
#[derive(Clone)]
enum Source {
    /// Its id
    Worker(String),
    /// One of its channels beside its console, by its name
    Channel(String, String),
    /// SyncBridge's own
    System,
}

impl Source {
    fn named(&self, operation: &str) -> &'static str {
        match (self, operation) {
            (Self::Worker(_), "listen-logs") => "worker/listen-logs",
            (Self::Worker(_), _) => "worker/unlisten-logs",
            (Self::Channel(..), "listen-logs") => "worker/listen-channel-logs",
            (Self::Channel(..), _) => "worker/unlisten-channel-logs",
            (Self::System, "listen-logs") => "system/listen-logs",
            (Self::System, _) => "system/unlisten-logs",
        }
    }

    fn args(&self) -> Vec<Value> {
        match self {
            Self::Worker(id) => vec![json!(id)],
            Self::Channel(id, channel) => vec![json!(id), json!(channel)],
            Self::System => vec![],
        }
    }

    fn tells(&self, event: &str, record: &Value) -> bool {
        match self {
            Self::Worker(id) => event == "worker/log" && text(record, "workerId") == *id,
            Self::Channel(id, channel) => {
                event == "worker/channel-log"
                    && text(record, "workerId") == *id
                    && text(record, "channel") == *channel
            }
            Self::System => event == "system/log",
        }
    }
}

/// As a query tells it: a text without its quotes
fn one_word(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// A record as it is told apart: the store gives it an id, the socket does
/// not
type Key = (i64, String, String);

/// Its moment and not the text of it, which may name another zone; its
/// message with no colours, which the store leaves out
fn key_of(r: &Value) -> Key {
    let moment = time_of(r).map_or(0, |t| t.as_millisecond());
    let said = clean(&text(r, "message")) + &transmitted_of(r);
    (moment, text(r, "level"), said)
}

/// What tells one of a channel's records from another
fn transmitted_of(r: &Value) -> String {
    ["direction", "event", "data"].map(|f| text(r, f)).concat()
}

fn time_of(r: &Value) -> Option<Timestamp> {
    r["timestamp"].as_str()?.parse().ok()
}

/// A worker's log as it is shown: what the store has, then what comes
struct Follow<'a> {
    session: &'a Session,
    pick: &'a LogPick,
    source: Source,
    /// `in`, `out` or `info`, of a channel's
    way: Option<PossibleValue>,
    component: Option<&'a str>,
    /// `--since`
    from: Option<Timestamp>,
    /// How many of each were shown
    shown: HashMap<Key, usize>,
    /// Those the socket gave as it was begun to listen: one of them may come
    /// again as it comes
    at_once: HashSet<(String, String)>,
    last: Option<Timestamp>,
    /// It is to end
    stopped: &'a dyn Fn() -> bool,
}

/// More than this and those of old are forgotten
const REMEMBERED: usize = 20_000;

impl Follow<'_> {
    fn ask(&self, start: Option<&str>, order: &str, limit: usize) -> Result<Vec<Value>> {
        let mut options = json!({ "order": order, "limit": limit, "decolorize": true });
        if let Some(start) = start {
            options["start"] = json!(start);
        }
        if let Some(level) = self.pick.level.and_then(|l| l.to_possible_value()) {
            options["level"] = json!(level.get_name());
        }
        if let Some(words) = &self.pick.search {
            options["search"] = json!(words);
        }
        if let Some(way) = &self.way {
            options["direction"] = json!([way.get_name()]);
        }
        if let Some(component) = self.component {
            options["component"] = json!(component);
        }
        if let Source::Channel(_, channel) = &self.source {
            options["channel"] = json!(channel);
        }
        match &self.source {
            Source::Worker(id) | Source::Channel(id, _) => list_of(
                self.session
                    .asker
                    .ask("worker/query-logs", vec![json!(id), options])?,
            ),
            /* Not over the socket: an engine's `system/query-logs` fails (1.43.0) */
            Source::System => {
                let options = options.as_object().into_iter().flatten();
                let query: Vec<_> = options.map(|(k, v)| (k.as_str(), one_word(v))).collect();
                self.session.api.list("/logs", &query)
            }
        }
    }

    fn history(&mut self, start: Option<&str>, limit: usize) -> Result<()> {
        let mut records = self.ask(start, "desc", limit)?;
        records.reverse();
        self.sync(&records);
        Ok(())
    }

    fn listen(&mut self) -> Result<()> {
        let answer = self
            .session
            .asker
            .ask(self.source.named("listen-logs"), self.source.args())?;
        let mut records = list_of(answer)?;
        records.reverse();
        self.at_once = records.iter().map(moment_of).collect();
        /* What the store had was shown: of these, those after it */
        let after = self.last.max(self.from);
        records.retain(|r| self.is_wanted(r) && time_of(r) >= after);
        self.sync(&records);
        Ok(())
    }

    /// After the connection was lost
    fn catch_up(&mut self) -> Result<()> {
        /* Page after page, until one brings nothing new: a page may be short
         * by its size too, and there be more */
        while let Some(last) = self.last {
            let start = last.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
            let records = self.ask(Some(&start), "asc", 1000)?;
            if self.sync(&records) == 0 || (self.stopped)() {
                break;
            }
        }
        self.listen()
    }

    /// Records asked for: of those alike, as many as were not shown yet
    fn sync(&mut self, records: &[Value]) -> usize {
        let mut new = 0;
        let mut here: HashMap<Key, usize> = HashMap::new();
        for r in records {
            let key = key_of(r);
            let nth = here.entry(key.clone()).or_default();
            *nth += 1;
            if *nth > self.shown.get(&key).copied().unwrap_or(0) {
                self.show(r);
                new += 1;
            }
        }
        new
    }

    fn live(&mut self, r: &Value) {
        if self.is_wanted(r) && !self.at_once.contains(&moment_of(r)) {
            self.show(r);
        }
    }

    fn show(&mut self, r: &Value) {
        if self.shown.len() > REMEMBERED {
            let last = self.last.map_or(0, |t| t.as_millisecond());
            self.shown.retain(|(time, _, _), _| *time >= last);
        }
        *self.shown.entry(key_of(r)).or_default() += 1;
        let out = &self.session.out;
        if out.json {
            out.json_line(r);
        } else {
            if let Some(skipped) = r["skipped"].as_u64() {
                out.note(&format!(
                    "{skipped} before this one came too fast to be shown: `log show` tells them"
                ));
            }
            if r["direction"].is_string() {
                out.row(&channels::transmitted(out, r));
            } else {
                out.row(&line_of(out, r));
            }
        }
        self.last = self.last.max(time_of(r));
    }

    /// As the host picks them, for those it sends unpicked
    fn is_wanted(&self, r: &Value) -> bool {
        let level = |l: Level| match l {
            Level::Fatal => 10,
            Level::Critical => 20,
            Level::Error => 30,
            Level::Warn => 40,
            Level::Info => 50,
            Level::Verbose | Level::Trace => 60,
            Level::Debug => 70,
        };
        let severe = self.pick.level.is_none_or(|least| {
            Level::from_str(&text(r, "level"), true).is_ok_and(|l| level(l) <= level(least))
        });
        let words = self.pick.search.as_deref().unwrap_or_default();
        let said = format!("{} {}", text(r, "message"), text(r, "details")).to_lowercase();
        severe
            && self
                .way
                .as_ref()
                .is_none_or(|w| text(r, "direction") == w.get_name())
            && self.component.is_none_or(|c| text(r, "component") == c)
            && words
                .to_lowercase()
                .split_whitespace()
                .all(|w| said.contains(w))
    }
}

/// When it was, and its number there
fn moment_of(r: &Value) -> (String, String) {
    (text(r, "timestamp"), text(r, "seq") + &transmitted_of(r))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn asked(typed: &[&str], status: u16) -> (Result<String>, Vec<String>, usize) {
        let mut typed = typed.iter();
        let (sent, told) = (RefCell::new(vec![]), RefCell::new(0));
        let ended = ask_until(
            || Ok(typed.next().unwrap().to_string()),
            |p| {
                sent.borrow_mut().push(p.to_owned());
                if p == "right" {
                    return Ok(p.to_owned());
                }
                let mut e = Failure::new(Exit::NoToken, "no");
                e.status = Some(status);
                Err(e)
            },
            |_| *told.borrow_mut() += 1,
        );
        (ended, sent.into_inner(), told.into_inner())
    }

    #[test]
    fn asks_three_times() {
        let (ended, sent, told) = asked(&["wrong", "", "right"], 401);
        assert_eq!(ended.unwrap(), "right");
        assert_eq!(
            (sent.as_slice(), told),
            (&["wrong".into(), "right".into()][..], 2)
        );
        let (ended, sent, told) = asked(&["a", "b", "c", "right"], 401);
        assert_eq!(
            (ended.unwrap_err().exit, sent.len(), told),
            (Exit::NoToken, 3, 2)
        );
        /* Another trouble is not the password's */
        let (ended, sent, _) = asked(&["a", "right"], 429);
        assert_eq!((ended.unwrap_err().status, sent.len()), (Some(429), 1));
    }
}
