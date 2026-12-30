//! The world, on a thread of its own. The rules are the engine's JavaScript, the very files the browsers get, run by V8;
//! everything around them is Rust. The thread keeps the clock and takes what the web side sends it, one thing at a time.
use crate::{site::Site, store::Cabinet};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, atomic::{AtomicUsize, Ordering}, mpsc},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc::UnboundedSender, oneshot};

/// What went wrong in the game, in its own words
macro_rules! trouble {
    ($scope:expr) => {{
        let stack = $scope.stack_trace().map(|s| s.to_rust_string_lossy($scope));
        stack.or_else(|| $scope.exception().map(|e| e.to_rust_string_lossy($scope))).unwrap_or_else(|| "unknown trouble".into())
    }};
}

pub struct Answer {
    pub status: u16,
    pub kind: String,
    pub body: String,
}
pub struct Question {
    pub method: &'static str,
    pub path: String,
    pub body: String,
    pub me: String,
}
/// The line to one open page. `waiting` counts the bytes it has not taken yet.
pub struct Line {
    pub to: UnboundedSender<String>,
    pub waiting: Arc<AtomicUsize>,
}
pub enum Order {
    Ask(Question, oneshot::Sender<Answer>),
    Enter { id: u32, from: String, me: String, walk: String, line: Line },
    Leave(u32),
    /// Keep everything and end; the sender hears when it is done
    Stop(oneshot::Sender<()>),
}
/// Somebody whose line has been stuck for long is let go; the page comes back by itself
const STUCK: usize = 8_000_000;

struct Lent {
    lines: HashMap<u32, Line>,
    cabinet: Cabinet,
    site: Arc<Site>,
    modules: HashMap<String, v8::Global<v8::Module>>,
    names: HashMap<std::num::NonZeroI32, String>,
    kit: bool,
}
thread_local!(static LENT: RefCell<Option<Lent>> = const { RefCell::new(None) });
fn lent<T>(f: impl FnOnce(&mut Lent) -> T) -> T {
    LENT.with(|l| f(l.borrow_mut().as_mut().expect("the game thread")))
}

/// Runs until it is told to stop. `ready` hears whether the world could be opened.
pub fn run(
    site: Arc<Site>,
    cabinet: Cabinet,
    options: serde_json::Value,
    kit: bool,
    orders: mpsc::Receiver<Order>,
    ready: oneshot::Sender<Result<(), String>>,
) {
    let entries = cabinet.entries();
    LENT.with(|l| {
        *l.borrow_mut() = Some(Lent { lines: HashMap::new(), cabinet, site, modules: HashMap::new(), names: HashMap::new(), kit })
    });
    let platform = v8::new_default_platform(0, false).make_shared();
    v8::V8::initialize_platform(platform);
    v8::V8::initialize();
    let isolate = &mut v8::Isolate::new(v8::CreateParams::default().heap_limits(0, 2 << 30));
    v8::scope!(let handles, isolate);
    let context = v8::Context::new(handles, Default::default());
    let scope = &mut v8::ContextScope::new(handles, context);

    if let Err(e) = open(scope, &entries, &options.to_string()) {
        let _ = ready.send(Err(e));
        return;
    }
    drop(entries);
    let _ = ready.send(Ok(()));

    let mut clocks = [("step", Duration::from_millis(500)), ("tell", Duration::from_millis(100)), ("hour", Duration::from_secs(3600))]
        .map(|(name, every)| (name, every, Instant::now() + every));
    loop {
        let now = Instant::now();
        for (name, every, next) in &mut clocks {
            if *next <= now {
                must(call(scope, name, &[]));
                *next = (*next + *every).max(now);
            }
        }
        let next = clocks.iter().map(|c| c.2).min().unwrap();
        match orders.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Order::Ask(q, reply)) => {
                let answer = must(call(scope, "ask", &[q.method, &q.path, &q.body, &q.me]));
                let (head, body) = answer.split_once('\n').unwrap_or(("[500,\"\"]", ""));
                let (status, kind): (u16, String) = serde_json::from_str(head).unwrap_or((500, String::new()));
                let _ = reply.send(Answer { status, kind, body: body.to_owned() });
            }
            Ok(Order::Enter { id, from, me, walk, line }) => {
                lent(|l| l.lines.insert(id, line));
                must(call(scope, "enter", &[&id.to_string(), &from, &me, &walk]));
            }
            Ok(Order::Leave(id)) => {
                lent(|l| l.lines.remove(&id));
                must(call(scope, "leave", &[&id.to_string()]));
            }
            Ok(Order::Stop(done)) => {
                if let Err(e) = call(scope, "save", &[]) {
                    eprintln!("The world could not be kept: {e}");
                }
                lent(|l| l.cabinet.finish());
                let _ = done.send(());
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The game answers wrong orders by itself. What still gets here is a fault in it, and a world in an unknown state must not
/// be kept: the server ends, and starts again from what was last kept.
fn must(r: Result<String, String>) -> String {
    r.unwrap_or_else(|e| {
        eprintln!("The game tripped over itself: {e}");
        lent(|l| l.cabinet.finish());
        std::process::exit(1)
    })
}

fn text<'s>(scope: &v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::String> {
    v8::String::new(scope, s).expect("a text that fits")
}

/// Calls game[name] with texts and gives back a text
fn call(scope: &mut v8::PinScope<'_, '_>, name: &str, args: &[&str]) -> Result<String, String> {
    v8::scope!(let scope, scope);
    v8::tc_scope!(let scope, scope);
    let global = scope.get_current_context().global(scope);
    let key = text(scope, "game");
    let game = global.get(scope, key.into()).and_then(|g| g.to_object(scope)).ok_or("no game")?;
    let key = text(scope, name);
    let f: v8::Local<v8::Function> = game.get(scope, key.into()).and_then(|f| f.try_into().ok()).ok_or("no such function")?;
    let args: Vec<v8::Local<v8::Value>> = args.iter().map(|a| text(scope, a).into()).collect();
    match f.call(scope, game.into(), &args) {
        Some(r) => Ok(r.to_rust_string_lossy(scope)),
        None => Err(trouble!(scope)),
    }
}

/// Lends the game what it needs, loads the engine and opens the world
fn open(scope: &mut v8::PinScope<'_, '_>, entries: &str, options: &str) -> Result<(), String> {
    v8::scope!(let scope, scope);
    v8::tc_scope!(let scope, scope);
    let global = scope.get_current_context().global(scope);
    let native = v8::Object::new(scope);
    macro_rules! lend {
        ($name:literal, $f:expr) => {
            let f = v8::Function::new(scope, $f).unwrap();
            let key = text(scope, $name);
            native.set(scope, key.into(), f.into());
        };
    }
    lend!("say", say);
    lend!("keep", keep);
    lend!("random", random);
    lend!("log", log);
    let key = text(scope, "native");
    global.set(scope, key.into(), native.into());

    // what browsers and Node have and bare V8 has not. Only plain data is ever cloned
    let code = text(scope, r#"
        globalThis.console=Object.fromEntries(['log','info','warn','error'].map(k=>[k,(...a)=>native.log(a.map(x=>x?.stack??String(x)).join(' '))]));
        globalThis.structuredClone=o=>{
         if(o===null||typeof o!='object')return o
         if(Array.isArray(o)){const a=o.slice();for(let i=0;i<a.length;i++)if(a[i]!==null&&typeof a[i]=='object')a[i]=structuredClone(a[i]);return a}
         const p=Object.getPrototypeOf(o);if(p!==Object.prototype&&p!==null)throw Error('Only plain data can be cloned here')
         const c={};for(const k of Object.keys(o))c[k]=structuredClone(o[k]);return c
        }
    "#);
    let done = v8::Script::compile(scope, code, None).and_then(|s| s.run(scope));
    if done.is_none() {
        return Err(trouble!(scope));
    }
    let Some(module) = load(scope, "world.mjs") else { return Err(trouble!(scope)) };
    if module.instantiate_module(scope, resolve).is_none() || module.evaluate(scope).is_none() {
        return Err(trouble!(scope));
    }
    if module.get_status() == v8::ModuleStatus::Errored {
        let e = module.get_exception();
        return Err(e.to_rust_string_lossy(scope));
    }
    let space = module.get_module_namespace().to_object(scope).unwrap();
    let key = text(scope, "open");
    let f: v8::Local<v8::Function> = space.get(scope, key.into()).unwrap().try_into().map_err(|_| "no open")?;
    let args = [text(scope, entries).into(), text(scope, options).into()];
    let this = v8::undefined(scope).into();
    if f.call(scope, this, &args).is_none() {
        return Err(trouble!(scope));
    }
    Ok(())
}

/// A module of the game by its path in the site, compiled once
fn load<'s>(scope: &v8::PinScope<'s, '_>, path: &str) -> Option<v8::Local<'s, v8::Module>> {
    if let Some(m) = lent(|l| l.modules.get(path).cloned()) {
        return Some(v8::Local::new(scope, m));
    }
    let code = lent(|l| {
        if path == "world.mjs" {
            let kit = if l.kit { "import {kit} from './art/js/kit.mjs'" } else { "" };
            return Some(include_str!("world.mjs").replace("/*KIT*/", kit));
        }
        l.site.source(path)
    });
    let Some(code) = code else {
        let m = text(scope, &format!("The game has no {path}"));
        let e = v8::Exception::error(scope, m);
        scope.throw_exception(e);
        return None;
    };
    let name = text(scope, path);
    let origin = v8::ScriptOrigin::new(scope, name.into(), 0, 0, false, 0, None, false, false, true, None);
    let code = text(scope, &code);
    let module = v8::script_compiler::compile_module(scope, &mut v8::script_compiler::Source::new(code, Some(&origin)))?;
    let kept = v8::Global::new(scope, module);
    lent(|l| {
        l.names.insert(module.get_identity_hash(), path.to_owned());
        l.modules.insert(path.to_owned(), kept)
    });
    Some(module)
}
fn resolve<'s>(
    context: v8::Local<'s, v8::Context>,
    wanted: v8::Local<'s, v8::String>,
    _: v8::Local<'s, v8::FixedArray>,
    from: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    v8::callback_scope!(unsafe scope, context);
    // hashes may meet: then the module itself decides
    let hash = from.get_identity_hash();
    let near = lent(|l| l.names.get(&hash).cloned());
    let near = near.filter(|n| lent(|l| l.modules.get(n).cloned()).is_some_and(|m| v8::Local::new(scope, m) == from)).or_else(|| {
        let all: Vec<_> = lent(|l| l.modules.iter().map(|(n, m)| (n.clone(), m.clone())).collect());
        all.into_iter().find(|(_, m)| v8::Local::new(scope, m) == from).map(|(n, _)| n)
    })?;
    let path = beside(&near, &wanted.to_rust_string_lossy(scope));
    load(scope, &path)
}
/// './b.mjs' or '../c/d.mjs', as written in the file at `near`
fn beside(near: &str, wanted: &str) -> String {
    let mut parts: Vec<&str> = near.split('/').collect();
    parts.pop();
    for p in wanted.split('/') {
        match p {
            "." | "" => {}
            ".." => { parts.pop(); }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

// --- what the game is lent ---------------------------------------------------------------------------------------------
fn arg(scope: &v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments, k: i32) -> String {
    args.get(k).to_rust_string_lossy(scope)
}
fn say(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Ok(id) = arg(scope, &args, 0).parse::<u32>() else { return };
    let (event, data) = (arg(scope, &args, 1), arg(scope, &args, 2));
    let message = if event.is_empty() { format!("data: {data}\n\n") } else { format!("event: {event}\ndata: {data}\n\n") };
    lent(|l| {
        let Some(line) = l.lines.get(&id) else { return };
        let size = message.len();
        // dropping the line ends the answer, and its end tells the game that this page has left
        if line.waiting.load(Ordering::Relaxed) > STUCK || line.to.send(message).is_err() {
            l.lines.remove(&id);
        } else {
            line.waiting.fetch_add(size, Ordering::Relaxed);
        }
    })
}
fn keep(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let name = arg(scope, &args, 0);
    let what = (!args.get(1).is_null_or_undefined()).then(|| arg(scope, &args, 1));
    if let Err(e) = lent(|l| l.cabinet.keep(name, what)) {
        let m = text(scope, &e);
        let e = v8::Exception::error(scope, m);
        scope.throw_exception(e);
    }
}
fn random(_: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, mut out: v8::ReturnValue) {
    out.set_double((getrandom::u64().expect("chance") >> 11) as f64 / (1u64 << 53) as f64)
}
fn log(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    println!("{}", arg(scope, &args, 0))
}

#[cfg(test)]
mod tests {
    use super::beside;
    #[test]
    fn paths() {
        assert_eq!(beside("js/host/host.mjs", "../world/rules.mjs"), "js/world/rules.mjs");
        assert_eq!(beside("art/js/walk/crowd.mjs", "../../../js/world/rules.mjs"), "js/world/rules.mjs");
        assert_eq!(beside("world.mjs", "./js/host/host.mjs"), "js/host/host.mjs");
    }
}
