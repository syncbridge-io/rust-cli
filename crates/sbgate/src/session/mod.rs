//! A prompt on an engine, live - its workers' changes told as
//! they happen, their logs and dashboards followed

mod actions;
mod allowed;
mod care;
mod channels;
mod contract;
mod dashboard;
mod editor;
mod footer;
mod help;
mod history;
mod learned;
mod library;
mod list;
mod live;
mod manage;
mod moving;
mod packages;
mod pairing;
mod plugin_actions;
mod plugins;
mod prompt;
mod screen;
mod settings;
mod socket;
mod system;
mod terminal;
mod users;
mod values;
mod versions;
mod welcome;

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
use crossterm::terminal::{Clear, ClearType, size};
use jiff::Timestamp;
use serde_json::{Value, json};
use ureq::http::Method;

use crate::cli::Cli;
use crate::signin::{self, SignedIn};
use care::Care;
use learned::Learned;
use live::Live;
use prompt::{
    Assistant, DashboardDo, Do, Held, HistoryDo, Line, LogDo, LogOf, Of, Other, WorkerDo, WorkersDo,
};
use sbcommon::api::{
    Api, Does, SIGN_IN_PREFIX, TOKEN_PREFIX, encode, engine_address, list_of, names_an_engine,
    wait_for,
};
use sbcommon::args::{Control, Level, LogPick, Which, by_its_new_name, of_its_owner, renamed};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::logs::{end_of, line_of, order_of, start_of};
use sbcommon::look::{self, Look, Row};
use sbcommon::output::{Out, changed, clean, short, text};
use sbcommon::pace::paced;
use sbcommon::sheet::{self, Sheet};
use sbcommon::update::Updates;
use sbcommon::workers::{RUNNING, Reach, asks_of, begin_and_watch, chosen, find, name_of, tell};
use socket::{Asker, News, Socket};
use welcome::Welcome;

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

    let busy = sbcommon::busy::begin();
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
    drop(busy);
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
    /// What was typed before is forgotten
    Forget,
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
        let user = clean(&text(user, "username"));
        let welcome = Welcome {
            name: &self.name,
            user: &user,
            workers: workers.len(),
            run,
        };
        let logo = if self.person && terminal::can() {
            let _ = terminal::begin_anew();
            size().ok()
        } else {
            None
        };
        match logo.and_then(|(w, h)| welcome.with_logo((w.into(), h.into()))) {
            Some(rows) => rows.iter().for_each(|row| self.out.note_row(row)),
            None => self.out.note(&welcome.plain()),
        }
        self.tell_waiting(&workers);
    }

    /// What waits for an approval. The plugins are asked for beside, where a
    /// person is there: no one waits for it
    fn tell_waiting(&self, workers: &[Value]) {
        const MOST: usize = 5;
        let asking: Vec<_> = workers
            .iter()
            .map(|w| (name_of(w), asks_of(w)))
            .filter(|(_, asks)| !asks.is_empty())
            .collect();
        for (name, asks) in asking.iter().take(MOST) {
            self.out.note(&format!(
                "{name}: waits for approval of {asks} (`worker permission list {}`)",
                prompt::typed(name)
            ));
        }
        if asking.len() > MOST {
            let more = asking.len() - MOST;
            self.out
                .note(&format!("{more} more workers wait for an approval"));
        }
        if self.person {
            let (api, live) = (self.api.clone(), self.live.clone());
            std::thread::spawn(move || {
                for waits in plugins::waiting(&api) {
                    live.tell_line(&waits);
                }
                if let Some(waits) = moving::waiting(&api) {
                    live.tell_line(&waits);
                }
            });
        }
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
        let packages = {
            let (api, link) = (self.api.clone(), self.live.clone());
            Learned::new(move |(): &()| {
                let connected = link.connected();
                connected.then(|| manage::installed(&api).ok()).flatten()
            })
        };
        let named = {
            let (api, link) = (self.api.clone(), self.live.clone());
            Learned::new(move |of: &Of| {
                if !link.connected() {
                    return None;
                }
                let of_worker = |said: &str, names: &dyn Fn(&Value, &str) -> Vec<Other>| {
                    find(&link.workers(), said)
                        .map(|w| names(&w, &text(&w, "id")))
                        .unwrap_or_default()
                };
                Some(match of {
                    Of::Channels(said) => of_worker(said, &|_, id| channels::names(&api, id)),
                    Of::Targets(said) => of_worker(said, &|_, id| allowed::targets(&api, id)),
                    Of::Waiting(said) => of_worker(said, &|_, id| allowed::ids(&api, id, true)),
                    Of::Answered(said) => of_worker(said, &|_, id| allowed::ids(&api, id, false)),
                    Of::Plugins => plugins::names(&api),
                    Of::PluginActions(plugin) => plugin_actions::names(&api, plugin),
                    Of::Answers(plugin) => plugin_actions::choices(&api, plugin),
                    Of::Variables | Of::Secrets => values::names(&api, of),
                    Of::Versions => versions::names(&api),
                    Of::Facet(of) => {
                        let found = packages::facets(&api, of);
                        found.into_iter().map(Other::named).collect()
                    }
                    Of::Settings => settings::names(&api),
                    Of::Apps => library::names(&api, prompt::Kind::App),
                    Of::Components => library::names(&api, prompt::Kind::Component),
                    Of::Users => users::names(&api),
                    Of::Restored => pairing::names(&api),
                })
            })
        };
        let live = self.live.clone();
        let (installed, others) = (packages.clone(), named.clone());
        Assistant {
            commands: prompt::commands(),
            workers: Box::new(move || live.named()),
            packages: Box::new(move |waits| match waits {
                true => installed.wait(&()),
                false => installed.peek(&()),
            }),
            others: Box::new(move |of, waits| match waits {
                true => others.wait(&of),
                false => others.peek(&of),
            }),
            forgets: Box::new(move || {
                packages.forget();
                named.forget();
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
        let ended = self.obey_into(line);
        /* No secret is kept, not even in this run's history */
        let typed = |e: &Failure| e.code.as_deref() == Some(sbcommon::settings::SECRET_TYPED);
        let kept = !prompt::split(prompt::command_of(line))
            .is_ok_and(|words| prompt::tells_a_secret(&words))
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

    /// Its answer goes to a file, if the line tells one: `workers list > a.json`
    fn obey_into(&self, line: &str) -> Result<(Then, Exit)> {
        let command = prompt::command_of(line);
        let words = prompt::split(command).map_err(Failure::usage)?;
        if prompt::tells_a_secret(&words) {
            return self.obey(command);
        }
        let reads = prompt::is_written(&words) == Ok(false);
        let _stops = reads.then(|| sbcommon::api::stops_when(interrupted));
        let Some(into) = prompt::into_of(line).map_err(Failure::usage)? else {
            return self.obey(line);
        };
        if words.is_empty() {
            return Err(Failure::usage(
                "The command comes first: workers list > workers.json",
            ));
        }
        let live = prompt::is_written(&words).map_err(Failure::usage)?;
        let path = manage::path_of(into.file.as_ref());
        let shown = path.display();
        if path.is_dir() {
            return Err(Failure::usage(format!("{shown} is a folder")));
        }
        if !into.after
            && path.exists()
            && !self
                .out
                .confirm(&format!("{shown} is there already. Write over it?"))?
        {
            return Ok((Then::GoOn, Exit::Failed));
        }
        let mut session = self.clone();
        let kind = path.extension().and_then(|e| e.to_str());
        session.out.json |=
            kind.is_some_and(|k| k.eq_ignore_ascii_case("json") || k.eq_ignore_ascii_case("jsonl"));
        let sheet = Sheet::new(path.clone(), into.after, live);
        let ended = sheet::write_to(Some(sheet.clone()), || session.obey(command))?;
        /* A live log tells it as it ends */
        if !live {
            self.written(&sheet)?;
        }
        Ok(ended)
    }

    fn written(&self, sheet: &Sheet) -> Result<()> {
        let lines = match sheet.end()? {
            1 => "1 line".to_owned(),
            n => format!("{n} lines"),
        };
        self.out
            .note(&format!("{}: {lines} written", sheet.path().display()));
        Ok(())
    }

    fn obey(&self, line: &str) -> Result<(Then, Exit)> {
        let words = prompt::split(line).map_err(Failure::usage)?;
        let line = match Line::try_parse_from(&words) {
            Ok(_) if prompt::tells_a_secret(&words) => {
                return Err(Failure::usage(prompt::not_typed(&words)));
            }
            Ok(line) => line,
            Err(e) => {
                let exit = match e.kind() {
                    ErrorKind::DisplayHelp => Exit::Done,
                    /* An object alone: what can be done to it */
                    ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => Exit::Usage,
                    _ => return Err(Failure::usage(prompt::wrong(&e, &words))),
                };
                self.tells_help(&words);
                return Ok((Then::GoOn, exit));
            }
        };
        let exit = match line.command {
            Do::Workers { action } => match action {
                WorkersDo::List(like) => self.workers(&like),
                WorkersDo::Live(like) => self.workers_live(&like)?,
                WorkersDo::Template { app, save } => self.template(&app, save.as_deref())?,
                WorkersDo::Create(new) => self.create(&new)?,
                WorkersDo::Start(which) => self.control(Control::Start, &which)?,
                WorkersDo::Stop(which) => self.control(Control::Stop, &which)?,
                WorkersDo::Restart(which) => self.control(Control::Restart, &which)?,
                WorkersDo::Install(which) => self.care(Care::Install, &which)?,
                WorkersDo::Reinstall(which) => self.care(Care::Reinstall, &which)?,
                WorkersDo::Update(which) => self.care(Care::Update, &which)?,
                WorkersDo::Migrate(which) => self.care(Care::Migrate, &which)?,
            },
            Do::Worker { action } => match action {
                WorkerDo::Show { worker } => self.show(&worker)?,
                WorkerDo::Start(one) => self.control(Control::Start, &one.into())?,
                WorkerDo::Stop(one) => self.control(Control::Stop, &one.into())?,
                WorkerDo::Restart(one) => self.control(Control::Restart, &one.into())?,
                WorkerDo::Autostart { worker, turn } => self.autostart(&worker, turn)?,
                WorkerDo::Set {
                    worker,
                    what,
                    value,
                } => self.set_own(&worker, what, &value)?,
                WorkerDo::Usage { worker } => self.usage(&worker)?,
                WorkerDo::ApplyLimits { worker } => self.apply_limits(&worker)?,
                WorkerDo::Install(one) => self.care(Care::Install, &one.into())?,
                WorkerDo::Reinstall(one) => self.care(Care::Reinstall, &one.into())?,
                WorkerDo::Update(one) => self.care(Care::Update, &one.into())?,
                WorkerDo::Migrate(one) => self.care(Care::Migrate, &one.into())?,
                WorkerDo::Delete { worker } => self.delete(&worker)?,
                WorkerDo::Log { action } => match action {
                    LogDo::Show(of) => self.log(&of.into(), false, &interrupted)?,
                    LogDo::Live(of) => self.follow(of.into())?,
                    LogDo::Clear { worker, channel } => {
                        self.clear_log(Some(&worker), channel.as_deref())?
                    }
                    LogDo::Channel { action } => self.channel(action)?,
                },
                WorkerDo::Profile { action } => self.profile(action)?,
                WorkerDo::Dashboard { action } => match action {
                    DashboardDo::Show { worker } => {
                        dashboard::run(self, &self.find(&worker)?, true)?
                    }
                    DashboardDo::Live { worker } => {
                        dashboard::run(self, &self.find(&worker)?, false)?
                    }
                    DashboardDo::Action { action } => self.action(action)?,
                },
                WorkerDo::Permission { action } => self.permission(action)?,
            },
            Do::Package { action } => self.package(action)?,
            Do::User { action } => self.user(action)?,
            Do::Console { action } => self.pairing(action)?,
            Do::Password => self.password()?,
            Do::Variable { action } => self.variable(action)?,
            Do::Secret { action } => self.secret(action)?,
            Do::Plugin { action } => self.plugin(action)?,
            Do::Setting { action } => self.setting(action)?,
            Do::System { action } => self.system(action)?,
            Do::Awake { time } => self.awake(time)?,
            Do::Live { off } => {
                let name = self.followed();
                let ends = off.is_some() && self.follow_no_more();
                self.out.note(&match name {
                    Some(name) if ends => format!("Ended: the live log of {name}"),
                    Some(name) if off.is_none() => format!("Live log of {name}"),
                    _ => "No log is live".into(),
                });
                Exit::Done
            }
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
            Do::History {
                action: HistoryDo::Clear,
            } => {
                history::clear()?;
                self.out.note("The saved commands are cleared");
                return Ok((Then::Forget, Exit::Done));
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
        let console = self.console().map_err(|e| {
            Failure::usage(format!(
                "{}. To go on as another, exit, and connect with `--user <name>`",
                e.message
            ))
        })?;
        console.login(&self.out, interrupted)?;
        let entered = self.api.enter_anew();
        /* The socket is the one's before, whether this one may enter or not */
        self.asker.open_again();
        entered?;
        let user = contract::greeted(&self.api, &self.name)?;
        self.out.tell(&format!(
            "Goes on with {} as {}",
            self.name,
            text(&user, "username")
        ));
        Ok(Exit::Done)
    }

    /// A page of its own between what was told and what comes, for a person
    fn tells_help(&self, words: &[String]) -> bool {
        let width = terminal::is_on().then(terminal::width);
        let Some(told) = help::of(&prompt::commands(), words, width) else {
            return false;
        };
        let told = match width {
            Some(_) => Row::default()
                .lines("\n", Look::Plain)
                .with(told)
                .lines("\n", Look::Plain),
            None => told,
        };
        self.out.row(&told);
        true
    }

    fn help(&self, command: &[String]) -> Result<Exit> {
        if self.tells_help(command) {
            return Ok(Exit::Done);
        }
        let commands = prompt::commands();
        let now = by_its_new_name(&commands, command);
        let now = now.or_else(|| of_its_owner(&commands, &renamed(command)));
        Err(Failure::usage(now.unwrap_or_else(|| {
            let said = command.join(" ");
            format!("No command \"{said}\": \"help\" lists them")
        })))
    }

    fn find(&self, said: &str) -> Result<Value> {
        find(&self.live.workers(), said)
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

    /// The command line does not tell the host: a question does, for no other
    /// one's to be answered
    fn confirm(&self, question: &str) -> Result<bool> {
        if terminal::is_on() && !question.contains(&self.name) {
            return self.out.confirm(&format!("{}: {question}", self.name));
        }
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
    pub fn follow(&self, args: LogOf) -> Result<Exit> {
        let sheet = sheet::now();
        if !terminal::is_on() {
            let ended = self.log(&args, true, &interrupted)?;
            if let Some(sheet) = &sheet {
                self.written(sheet)?;
            }
            return Ok(ended);
        }
        let mut name = match &args.worker {
            Some(worker) => sbcommon::workers::name_of(&self.find(worker)?),
            None => "SyncBridge itself".into(),
        };
        if let Some(channel) = &args.channel {
            name += &format!(" ({channel})");
        }
        if let Some(sheet) = &sheet {
            name += &format!(" > {}", sheet.path().display());
        }
        /* One at a time: the lines do not tell whose they are */
        self.follow_no_more();
        let stop = Arc::new(AtomicBool::new(false));
        let (session, stopped) = (self.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let stopped = || stopped.load(Ordering::Relaxed);
            let ended = sheet::write_to(sheet.clone(), || session.log(&args, true, &stopped));
            let ended = ended.and_then(|_| sheet.map_or(Ok(()), |s| session.written(&s)));
            if let Err(e) = ended {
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

    pub fn log(&self, args: &LogOf, follow: bool, stopped: &dyn Fn() -> bool) -> Result<Exit> {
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
            ways: args
                .direction
                .iter()
                .filter_map(ValueEnum::to_possible_value)
                .collect(),
            end: end_of(&args.span)?,
            component: args.component.as_deref(),
            source: source.clone(),
            from: start.as_deref().and_then(|s| s.parse().ok()),
            shown: HashMap::new(),
            at_once: HashSet::new(),
            last: None,
            stopped,
        };
        log.history(start.as_deref(), order_of(&args.span), pick.lines as usize)?;
        if !follow {
            return Ok(Exit::Done);
        }
        if let Err(e) = log.listen() {
            self.out.failure(&e);
        }
        if !self.out.json && !terminal::is_on() {
            self.out.note("Live: Ctrl-C goes back to the prompt");
        }
        let sheet = sheet::now();
        if let Some(sheet) = &sheet {
            sheet.begin();
        }
        while !stopped() && !sheet.as_ref().is_some_and(|s| s.is_lost()) {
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
    ways: Vec<PossibleValue>,
    /// `--until`
    end: Option<String>,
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
        if let Some(end) = &self.end {
            options["end"] = json!(end);
        }
        if !self.ways.is_empty() {
            let ways = self.ways.iter().map(PossibleValue::get_name);
            options["direction"] = ways.collect();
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

    fn history(&mut self, start: Option<&str>, order: &str, limit: usize) -> Result<()> {
        let mut records = self.ask(start, order, limit)?;
        if order == "desc" {
            records.reverse();
        }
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
                    "{skipped} before this one came too fast to be shown: `worker log show` tells them"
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
            && (self.ways.is_empty()
                || self
                    .ways
                    .iter()
                    .any(|w| text(r, "direction") == w.get_name()))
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
