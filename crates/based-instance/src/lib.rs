//! One running Based per profile.
//!
//! The first process to lock `<dir>/lock` is the running copy. It listens on a
//! local endpoint in the same folder; a later launch finds the lock taken, sends
//! its [`Request`] there and exits. The OS drops the lock when a process dies, so
//! a crash leaves nothing that blocks the next launch, and only the lock's holder
//! ever replaces the endpoint.

mod protocol;

#[cfg(unix)]
#[path = "unix.rs"]
mod endpoint;
#[cfg(windows)]
#[path = "windows.rs"]
mod endpoint;

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;
use tokio::time as timer;

/// How often a launch that found the lock taken tries again.
const RETRY: Duration = Duration::from_millis(50);

/// What a launch asks the running copy to do. Paths are absolute, and are
/// `OsString`s because serde refuses a `PathBuf` that is not UTF-8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Bring the window forward.
    Focus,
    /// Show the project in this folder.
    OpenProject(OsString),
    OpenFiles(Vec<OsString>),
}

/// How a launch ended up.
pub enum Launch {
    /// No other copy is running: start the app, and keep this while it runs.
    First(Instance),
    /// The running copy took the request.
    HandedOff,
    /// Another copy holds the lock, but did not answer in time.
    NoAnswer,
}

/// Become the running copy of the profile in `dir`, or hand `request` to the one
/// there is. Keeps trying for `patience`: a copy that is starting does not listen
/// yet, and one that is quitting is about to release the lock.
pub fn launch(dir: &Path, request: &Request, patience: Duration) -> io::Result<Launch> {
    endpoint::create_dir(dir)?;
    let runtime = runtime()?;
    let deadline = Instant::now() + patience;
    loop {
        if let Some(instance) = Instance::try_claim(dir)? {
            return Ok(Launch::First(instance));
        }
        match runtime.block_on(protocol::send(dir, request)) {
            Ok(()) => return Ok(Launch::HandedOff),
            Err(err) => log::debug!("the running copy did not take the request: {err}"),
        }
        if Instant::now() >= deadline {
            return Ok(Launch::NoAnswer);
        }
        thread::sleep(RETRY);
    }
}

/// Become the running copy once the one that started this process has exited.
/// `None` if it is still there after `patience`.
pub fn take_over(dir: &Path, patience: Duration) -> io::Result<Option<Instance>> {
    endpoint::create_dir(dir)?;
    let deadline = Instant::now() + patience;
    loop {
        let instance = Instance::try_claim(dir)?;
        if instance.is_some() || Instant::now() >= deadline {
            return Ok(instance);
        }
        thread::sleep(RETRY);
    }
}

/// The running copy's claim on its profile, given up on drop.
pub struct Instance {
    dir: PathBuf,
    listener: Option<Listener>,
    /// Held, never read. Declared last: the listener stops before the lock goes.
    _lock: File,
}

struct Listener {
    /// Dropped to stop the thread.
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Instance {
    fn try_claim(dir: &Path) -> io::Result<Option<Self>> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self {
                dir: dir.to_path_buf(),
                listener: None,
                _lock: lock,
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(err)) => Err(err),
        }
    }

    /// Pass what later launches ask for to `accept`, on a thread of its own.
    /// `accept` returns whether it took the request; a launch that is turned away
    /// tries again until this process is gone.
    pub fn listen(
        &mut self,
        accept: impl Fn(Request) -> bool + Send + Sync + 'static,
    ) -> io::Result<()> {
        let runtime = runtime()?;
        let mut endpoint = {
            let _entered = runtime.enter();
            endpoint::Endpoint::bind(&self.dir)?
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let accept: Arc<protocol::Accept> = Arc::new(accept);
        let serve = async move {
            loop {
                match endpoint.accept().await {
                    Ok(stream) => {
                        tokio::spawn(protocol::receive(stream, accept.clone()));
                    }
                    Err(err) => {
                        log::warn!("listening for other launches: {err}");
                        timer::sleep(RETRY).await;
                    }
                }
            }
        };
        let thread = thread::Builder::new()
            .name("based-instance".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        _ = stopped => {}
                        () = serve => {}
                    }
                });
            })?;
        self.listener = Some(Listener {
            stop: Some(stop),
            thread: Some(thread),
        });
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn runtime() -> io::Result<Runtime> {
    Builder::new_current_thread().enable_all().build()
}
