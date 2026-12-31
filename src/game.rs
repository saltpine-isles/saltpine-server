//! The world, on a thread of its own. The rules are the engine's JavaScript, the very files the browsers get, run by
//! QuickJS; everything around them is Rust. The thread keeps the clock and takes what the web side sends it, one thing at a
//! time. Nothing gets here before the password (http.rs).
use crate::{chance, site::Site, store::Cabinet};
use rquickjs::{
    CatchResultExt, Context, Ctx, Exception, FromJs, Function, IntoJs, Module, Object, Result, Runtime,
    function::IntoArgs,
    loader::{ImportAttributes, Loader, Resolver},
    module::Declared,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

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
    pub role: &'static str,
}
/// The line to one open page. `waiting` counts the bytes it has not taken yet.
pub struct Line {
    pub to: Sender<Arc<str>>,
    pub waiting: Arc<AtomicUsize>,
}
pub enum Order {
    Ask(Question, Sender<Answer>),
    Enter { id: u32, from: String, me: String, role: &'static str, walk: String, line: Line },
    Leave(u32),
}
pub struct Options {
    pub bring: bool,
    pub most: u32,
    pub fog: bool,
    pub take: bool,
    /// is there an admins' word?
    pub admins: bool,
}

/// A page this far behind is let go; it comes back by itself
const STUCK: usize = 4_000_000;
/// The machine it was made for has 500 MB for all of it. A request that would need more gets an error, and the game goes on
const MEMORY: usize = 400 << 20;
/// Nothing the game does takes this long, unless it is caught in a loop
const PATIENCE: Duration = Duration::from_secs(60);

type Lines = Rc<RefCell<HashMap<u32, Line>>>;
struct Clock(Rc<Cell<Option<Instant>>>);

/// Runs until `stop` is set. `ready` hears whether the world could be opened.
pub fn run(site: Arc<Site>, cabinet: Cabinet, options: Options, orders: Receiver<Order>, ready: Sender<std::result::Result<(), String>>, stop: &'static AtomicBool) {
    let cabinet = Rc::new(RefCell::new(cabinet));
    let lines = Lines::default();
    let clock = Clock(Rc::default());
    let rt = Runtime::new().expect("a JavaScript engine");
    rt.set_memory_limit(MEMORY);
    rt.set_max_stack_size(4 << 20);
    rt.set_loader(Files(site.clone()), Files(site.clone()));
    let until = clock.0.clone();
    rt.set_interrupt_handler(Some(Box::new(move || until.get().is_some_and(|t| Instant::now() > t))));
    let context = Context::full(&rt).expect("a JavaScript context");
    context.with(|ctx| {
        let opened = lend(&ctx, &lines, &cabinet).and_then(|()| {
            Module::evaluate(ctx.clone(), "world.mjs", world(&site))?.finish::<()>()?;
            let o = Object::new(ctx.clone())?;
            o.set("bring", options.bring)?;
            o.set("most", options.most)?;
            o.set("fog", options.fog)?;
            o.set("take", options.take)?;
            o.set("admins", options.admins)?;
            o.set("code", site.build.as_str())?;
            let entries: Vec<_> = cabinet.borrow().entries().into_iter().map(|e| (e.name, e.text, e.when)).map(Entry).collect();
            game(&ctx, "open")?.call::<_, ()>((entries, o))
        });
        if let Err(e) = opened.catch(&ctx) {
            let _ = ready.send(Err(format!("The game did not start: {e}")));
            return;
        }
        let _ = ready.send(Ok(()));
        let call = |name: &str| clock.time::<_, ()>(&ctx, &cabinet, name, ());

        let mut clocks = [("step", 500), ("tell", 100), ("hour", 3_600_000)].map(|(n, ms)| (n, Duration::from_millis(ms), Instant::now() + Duration::from_millis(ms)));
        loop {
            let now = Instant::now();
            for (name, every, next) in &mut clocks {
                if *next <= now {
                    call(name);
                    *next = (*next + *every).max(now);
                }
            }
            if stop.load(Ordering::Relaxed) {
                call("save");
                cabinet.borrow_mut().finish();
                return;
            }
            let next = clocks.iter().map(|c| c.2).min().unwrap();
            match orders.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(Order::Ask(q, reply)) => {
                    let Three(status, kind, body) = clock.time(&ctx, &cabinet, "ask", (q.method, q.path, q.body, q.me, q.role));
                    let _ = reply.send(Answer { status, kind, body });
                }
                Ok(Order::Enter { id, from, me, role, walk, line }) => {
                    lines.borrow_mut().insert(id, line);
                    clock.time::<_, ()>(&ctx, &cabinet, "enter", (id, from, me, role, walk));
                }
                Ok(Order::Leave(id)) => {
                    lines.borrow_mut().remove(&id);
                    clock.time::<_, ()>(&ctx, &cabinet, "leave", (id,));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}
fn game<'js>(ctx: &Ctx<'js>, name: &str) -> Result<Function<'js>> {
    ctx.globals().get::<_, Object>("game")?.get(name)
}
impl Clock {
    /// Calls the game. It answers wrong orders by itself. What still goes wrong is a fault in it, and a world in an unknown
    /// state must not be kept: the server ends, and starts again from what was last kept (store.rs, tripped).
    fn time<'js, A: IntoArgs<'js>, R: FromJs<'js>>(&self, ctx: &Ctx<'js>, cabinet: &RefCell<Cabinet>, name: &str, args: A) -> R {
        self.0.set(Some(Instant::now() + PATIENCE));
        let r = game(ctx, name).and_then(|f| f.call::<A, R>(args)).catch(ctx);
        self.0.set(None);
        r.unwrap_or_else(|e| {
            eprintln!("The game tripped over itself: {e}");
            let mut c = cabinet.borrow_mut();
            c.finish();
            c.tripped();
            std::process::exit(1)
        })
    }
}

// --- the game's files, as modules --------------------------------------------------------------------------------------
struct Files(Arc<Site>);
/// './b.mjs' or '../c/d.mjs', as written in the file at `near`
fn beside(near: &str, wanted: &str) -> String {
    let mut parts: Vec<&str> = near.split('/').collect();
    parts.pop();
    for p in wanted.split('/') {
        match p {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}
fn world(site: &Site) -> String {
    include_str!("world.mjs").replace("/*KIT*/", if site.art { "import {kit} from './art/js/kit.mjs'" } else { "" })
}
impl Resolver for Files {
    fn resolve<'js>(&mut self, _: &Ctx<'js>, near: &str, wanted: &str, _: Option<ImportAttributes<'js>>) -> Result<String> {
        Ok(beside(near, wanted))
    }
}
impl Loader for Files {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, path: &str, _: Option<ImportAttributes<'js>>) -> Result<Module<'js, Declared>> {
        match self.0.source(path) {
            Some(code) => Module::declare(ctx.clone(), path, code),
            None => Err(Exception::throw_message(ctx, &format!("The game has no {path}"))),
        }
    }
}

// --- what goes in and out ------------------------------------------------------------------------------------------------
struct Entry((String, String, f64));
impl<'js> IntoJs<'js> for Entry {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<rquickjs::Value<'js>> {
        let a = rquickjs::Array::new(ctx.clone())?;
        a.set(0, self.0.0)?;
        a.set(1, self.0.1)?;
        a.set(2, self.0.2)?;
        a.into_js(ctx)
    }
}
struct Three(u16, String, String);
impl<'js> FromJs<'js> for Three {
    fn from_js(ctx: &Ctx<'js>, v: rquickjs::Value<'js>) -> Result<Self> {
        let a = rquickjs::Array::from_js(ctx, v)?;
        Ok(Self(a.get(0)?, a.get(1)?, a.get(2)?))
    }
}

/// What browsers and Node have and QuickJS has not, and what the server does for the game
fn lend(ctx: &Ctx<'_>, lines: &Lines, cabinet: &Rc<RefCell<Cabinet>>) -> Result<()> {
    let native = Object::new(ctx.clone())?;
    let l = lines.clone();
    let mut last: Arc<str> = "".into();
    native.set("say", Function::new(ctx.clone(), rquickjs::function::MutFn::new(move |id: u32, event: String, data: String| {
        let message = if event.is_empty() { format!("data: {data}\n\n") } else { format!("event: {event}\ndata: {data}\n\n") };
        // many hear the same: they share one copy
        if *last != *message {
            last = message.into();
        }
        let mut l = l.borrow_mut();
        let Some(line) = l.get(&id) else { return };
        // dropping the line ends the answer, and its end tells the game that this page has left
        if line.waiting.fetch_add(last.len(), Ordering::Relaxed) > STUCK || line.to.send(last.clone()).is_err() {
            l.remove(&id);
        }
    }))?)?;
    let c = cabinet.clone();
    native.set("keep", Function::new(ctx.clone(), move |ctx: Ctx<'_>, name: String, what: Option<String>| c.borrow().keep(name, what).map_err(|e| Exception::throw_message(&ctx, &e)))?)?;
    native.set("random", Function::new(ctx.clone(), || (u64::from_le_bytes(chance()) >> 11) as f64 / (1u64 << 53) as f64)?)?;
    native.set("log", Function::new(ctx.clone(), |t: String| println!("{t}"))?)?;
    ctx.globals().set("native", native)?;
    // only plain data is ever cloned
    ctx.eval::<(), _>(
        r#"
        globalThis.console=Object.fromEntries(['log','info','warn','error'].map(k=>[k,(...a)=>native.log(a.map(x=>x?.stack?x+'\n'+x.stack:String(x)).join(' '))]))
        Math.random=native.random
        globalThis.structuredClone=o=>{
         if(o===null||typeof o!='object')return o
         if(Array.isArray(o)){const a=o.slice();for(let i=0;i<a.length;i++)if(a[i]!==null&&typeof a[i]=='object')a[i]=structuredClone(a[i]);return a}
         const p=Object.getPrototypeOf(o);if(p!==Object.prototype&&p!==null)throw Error('Only plain data can be cloned here')
         const c={};for(const k of Object.keys(o))c[k]=structuredClone(o[k]);return c
        }
        undefined"#,
    )
}

#[cfg(test)]
mod tests {
    use super::beside;
    #[test]
    fn paths() {
        assert_eq!(beside("js/host/host.mjs", "../world/rules.mjs"), "js/world/rules.mjs");
        assert_eq!(beside("art/js/walk/crowd.mjs", "../../../js/world/rules.mjs"), "js/world/rules.mjs");
        assert_eq!(beside("world.mjs", "./js/host/host.mjs"), "js/host/host.mjs");
        assert_eq!(beside("world.mjs", "../../../etc/passwd"), "etc/passwd"); // a name in the site, where there is no such file
    }
}
