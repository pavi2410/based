//! Two launches against one profile, and what is left when one dies.

use std::env;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use based_instance::{Instance, Launch, Request, launch, take_over};

/// Long enough for a busy CI machine; no passing test waits this long.
const LONG: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_millis(200);

fn first(dir: &Path) -> Instance {
    match launch(dir, &Request::Focus, LONG).unwrap() {
        Launch::First(instance) => instance,
        Launch::HandedOff => panic!("handed off"),
        Launch::NoAnswer => panic!("no answer"),
    }
}

/// A running copy that takes everything.
fn running(dir: &Path) -> (Instance, Receiver<Request>) {
    let mut instance = first(dir);
    let (sender, requests) = channel();
    instance
        .listen(move |request| sender.send(request).is_ok())
        .unwrap();
    (instance, requests)
}

fn hands_off(dir: &Path, request: &Request) -> bool {
    matches!(launch(dir, request, LONG).unwrap(), Launch::HandedOff)
}

#[test]
fn later_launches_hand_over_their_requests() {
    let dir = tempfile::tempdir().unwrap();
    let (_running, requests) = running(dir.path());
    for request in [
        Request::Focus,
        Request::OpenProject("/work/shop".into()),
        Request::OpenFiles(vec!["/data/a\n b.db".into(), "/data/база.db".into()]),
        // More than a pipe or socket buffers at once.
        Request::OpenFiles(vec!["/data/a.db".into(); 100_000]),
    ] {
        assert!(hands_off(dir.path(), &request));
        assert_eq!(requests.recv_timeout(LONG).unwrap(), request);
    }
}

#[test]
#[cfg(unix)]
fn paths_need_not_be_utf8() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let dir = tempfile::tempdir().unwrap();
    let (_running, requests) = running(dir.path());
    let request = Request::OpenFiles(vec![OsString::from_vec(b"/data/\xff.db".to_vec())]);
    assert!(hands_off(dir.path(), &request));
    assert_eq!(requests.recv_timeout(LONG).unwrap(), request);
}

#[test]
#[cfg(unix)]
fn only_this_user_can_reach_the_running_copy() {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o755)).unwrap();
    let _running = running(dir.path());
    let mode = fs::metadata(dir.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn profiles_do_not_see_each_other() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let _a = running(a.path());
    let _b = first(b.path());
}

#[test]
fn a_launch_waits_for_a_copy_that_is_still_starting() {
    let dir = tempfile::tempdir().unwrap();
    let mut starting = first(dir.path());
    thread::scope(|s| {
        let second = s.spawn(|| hands_off(dir.path(), &Request::Focus));
        thread::sleep(SHORT);
        starting.listen(|_| true).unwrap();
        assert!(second.join().unwrap());
    });
}

#[test]
fn a_launch_turned_away_by_a_quitting_copy_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut quitting = first(dir.path());
    let asked = Arc::new(AtomicBool::new(false));
    let flag = asked.clone();
    quitting
        .listen(move |_| {
            flag.store(true, Ordering::SeqCst);
            false
        })
        .unwrap();
    thread::scope(|s| {
        let second = s.spawn(|| first(dir.path()));
        while !asked.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!second.is_finished());
        drop(quitting);
        second.join().unwrap();
    });
}

#[test]
fn a_copy_that_never_answers_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let _silent = first(dir.path());
    let second = launch(dir.path(), &Request::Focus, SHORT).unwrap();
    assert!(matches!(second, Launch::NoAnswer));
}

#[test]
fn a_restarted_copy_replaces_the_old_one_instead_of_asking_it() {
    let dir = tempfile::tempdir().unwrap();
    let (old, requests) = running(dir.path());
    assert!(take_over(dir.path(), SHORT).unwrap().is_none());
    thread::scope(|s| {
        let new = s.spawn(|| take_over(dir.path(), LONG).unwrap());
        thread::sleep(SHORT);
        drop(old);
        assert!(new.join().unwrap().is_some());
    });
    assert!(requests.try_recv().is_err());
}

#[test]
fn launches_at_the_same_moment_leave_one_running() {
    const LAUNCHES: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let ready = Barrier::new(LAUNCHES);
    let running: Vec<_> = thread::scope(|s| {
        let launches: Vec<_> = (0..LAUNCHES)
            .map(|_| {
                s.spawn(|| {
                    ready.wait();
                    match launch(dir.path(), &Request::Focus, LONG).unwrap() {
                        Launch::First(mut instance) => {
                            instance.listen(|_| true).unwrap();
                            Some(instance)
                        }
                        Launch::HandedOff => None,
                        Launch::NoAnswer => panic!("no answer"),
                    }
                })
            })
            .collect();
        launches
            .into_iter()
            .filter_map(|l| l.join().unwrap())
            .collect()
    });
    assert_eq!(running.len(), 1);
}

const CRASH_DIR: &str = "BASED_INSTANCE_TEST_DIR";

/// Not a test of its own: the process [`a_crashed_copy_blocks_nothing`] kills.
#[test]
#[ignore = "run by a_crashed_copy_blocks_nothing"]
fn run_until_killed() {
    let dir = env::var_os(CRASH_DIR).unwrap();
    let _running = running(Path::new(&dir));
    println!("\nrunning");
    thread::sleep(LONG);
}

#[test]
fn a_crashed_copy_blocks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env::current_exe().unwrap())
        .args(["--exact", "run_until_killed", "--ignored", "--nocapture"])
        .env(CRASH_DIR, dir.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(output.any(|line| line.unwrap() == "running"));
    assert!(hands_off(dir.path(), &Request::Focus));

    child.kill().unwrap();
    child.wait().unwrap();
    let started = Instant::now();
    let (_running, _requests) = running(dir.path());
    assert!(started.elapsed() < LONG / 2);
    assert!(hands_off(dir.path(), &Request::Focus));
}
