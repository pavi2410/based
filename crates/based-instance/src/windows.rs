//! A named pipe, whose random name is in a file in the profile folder.
//!
//! Pipe names are visible to every user, so a fixed one could be taken first by
//! another user to receive our requests. The default permissions let only this
//! user, administrators and the system write to the pipe.

use std::fs;
use std::io;
use std::mem;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use uuid::Uuid;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

fn name_file(dir: &Path) -> PathBuf {
    dir.join("pipe")
}

pub fn create_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

pub struct Endpoint {
    name: String,
    /// The pipe end the next launch connects to.
    next: NamedPipeServer,
}

impl Endpoint {
    /// Call with the lock held: it replaces the name a crashed copy left behind.
    pub fn bind(dir: &Path) -> io::Result<Self> {
        let name = format!(r"\\.\pipe\based-{}", Uuid::new_v4());
        let next = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&name)?;
        fs::write(name_file(dir), &name)?;
        Ok(Self { name, next })
    }

    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        let connected = self.next.connect().await;
        // Also after an error: this end cannot be connected to again.
        let next = ServerOptions::new()
            .reject_remote_clients(true)
            .create(&self.name)?;
        let current = mem::replace(&mut self.next, next);
        connected.map(|()| current)
    }
}

pub async fn connect(dir: &Path) -> io::Result<NamedPipeClient> {
    let client = ClientOptions::new().open(fs::read_to_string(name_file(dir))?)?;
    allow_focus(&client);
    Ok(client)
}

/// Windows lets only the program the user just started come to the front. Pass
/// that on to the running copy.
fn allow_focus(client: &NamedPipeClient) {
    let mut server = 0;
    // SAFETY: the handle is an open pipe for as long as `client` lives, and
    // `server` is a valid place to write the id to.
    unsafe {
        if GetNamedPipeServerProcessId(client.as_raw_handle(), &mut server) != 0 {
            AllowSetForegroundWindow(server);
        }
    }
}
