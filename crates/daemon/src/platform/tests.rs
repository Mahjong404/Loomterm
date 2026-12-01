use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use super::{Accept, Connection, Endpoint, Server};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let now = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
        Self(std::env::temp_dir().join(format!("lt-{}-{now:x}", std::process::id())))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn idle_accept_is_woken_and_can_accept_a_subsequent_connection() {
    let directory = TestDirectory::new();
    let endpoint = Endpoint::new(&directory.0).unwrap();
    let mut server = endpoint.bind().unwrap();
    assert_eq!(endpoint.bind().err().unwrap().kind(), ErrorKind::AddrInUse);
    let wake = server.wake_handle();

    std::thread::scope(|scope| {
        scope.spawn(|| {
            wake.wake();
        });
        assert!(matches!(
            server.accept(Some(deadline()), false).unwrap(),
            Accept::Woken
        ));
    });

    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut client = endpoint.connect(deadline()).unwrap();
            client.write_all(b"ping").unwrap();
            let mut reply = [0; 4];
            client.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"pong");
        });
        let mut client = accept(&mut server);
        client.set_deadline(deadline());
        let mut request = [0; 4];
        client.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"ping");
        client.write_all(b"pong").unwrap();
        client.finish_response().unwrap();
    });
}

#[test]
fn timed_out_client_can_keep_its_handle_without_blocking_the_listener() {
    let directory = TestDirectory::new();
    let endpoint = Endpoint::new(&directory.0).unwrap();
    let mut server = endpoint.bind().unwrap();
    let (timed_out, after_timeout) = mpsc::channel();

    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _idle_client = endpoint.connect(deadline()).unwrap();
            after_timeout.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut client = endpoint.connect(deadline()).unwrap();
            client.write_all(b"next").unwrap();
        });
        let mut client = accept(&mut server);
        client.set_deadline(Instant::now() + Duration::from_millis(40));
        assert_eq!(
            client.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        drop(client);
        timed_out.send(()).unwrap();
        let mut client = accept(&mut server);
        client.set_deadline(deadline());
        let mut request = [0; 4];
        client.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"next");
    });
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn accept(server: &mut Server) -> Connection {
    let Accept::Connection(connection) = server.accept(Some(deadline()), true).unwrap() else {
        panic!("expected a test client before the deadline");
    };
    connection
}
