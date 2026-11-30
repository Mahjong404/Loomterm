#![cfg(windows)]

use alacritty_terminal::term;
use std::io::{self, Read};
use std::sync::mpsc;

// Compile the production handshake in the application suite, which runs on both Windows targets.
#[path = "../vendor/alacritty_terminal/src/tty/windows/startup.rs"]
mod startup;

const QUERY: &[u8] = b"\x1b[c";
const MODES: &[u8] = b"\x1b[?1004h\x1b[?9001h";
const SHOW: &[u8] = b"\x1b[1t";

fn handshake(visibility: &[u8]) -> Vec<u8> {
    [visibility, QUERY, MODES].concat()
}

fn replay(mut output: impl Read, request: mpsc::Sender<()>) -> Vec<u8> {
    let mut buffer = [0; startup::PREFIX_LEN];
    let len = startup::read_prefix(&mut output, &mut buffer, request);
    let mut replayed = buffer[..len].to_vec();
    output.read_to_end(&mut replayed).unwrap();
    replayed
}

#[test]
fn answers_only_the_startup_query_at_every_boundary() {
    let tail = [b"ordinary text".as_slice(), QUERY, b"done"].concat();
    for visibility in [b"".as_slice(), SHOW] {
        let stream = [handshake(visibility).as_slice(), tail.as_slice()].concat();
        let expected = [visibility, MODES, tail.as_slice()].concat();
        for split in 0..=stream.len() {
            let (done, request, reply) = startup::Startup::new();
            let output = stream[..split].chain(&stream[split..]);
            assert_eq!(replay(output, request), expected, "split {split}");
            let mut input = Vec::new();
            reply.write(&mut input);
            done.wait();
            assert_eq!(input, term::PRIMARY_DEVICE_ATTRIBUTES.as_bytes());
        }
    }
}

#[test]
fn passes_through_non_startup_output_and_incomplete_prefixes() {
    let wrong = [SHOW, QUERY, b"\x1b[?1004h\x1b[?9002h"].concat();
    let complete = handshake(SHOW);
    let inputs = [b"text", QUERY, wrong.as_slice()]
        .into_iter()
        .chain((0..complete.len()).map(|len| &complete[..len]));
    for input in inputs {
        let (done, request, reply) = startup::Startup::new();
        assert_eq!(replay(input, request), input);
        let mut written = Vec::new();
        reply.write(&mut written);
        done.wait();
        assert!(written.is_empty());
    }
}

#[test]
fn retries_interrupted_reads_and_replays_bytes_on_io_error() {
    let complete = handshake(SHOW);
    let (request, query) = mpsc::channel();
    let mut steps = [
        Ok(&complete[..3]),
        Err(io::ErrorKind::Interrupted),
        Ok(&complete[3..]),
    ]
    .into_iter();
    let mut source = ReadSteps(&mut steps);
    let mut buffer = [0; startup::PREFIX_LEN];
    let len = startup::read_prefix(&mut source, &mut buffer, request);
    assert_eq!(&buffer[..len], [SHOW, MODES].concat());
    query.try_recv().unwrap();
    assert_eq!(query.try_recv(), Err(mpsc::TryRecvError::Disconnected));

    let (request, query) = mpsc::channel();
    let mut steps = [Ok(&complete[..6]), Err(io::ErrorKind::BrokenPipe)].into_iter();
    let mut source = ReadSteps(&mut steps);
    let len = startup::read_prefix(&mut source, &mut buffer, request);
    assert_eq!(&buffer[..len], &complete[..6]);
    assert_eq!(query.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

struct ReadSteps<'a, I>(&'a mut I);

impl<'a, I: Iterator<Item = Result<&'a [u8], io::ErrorKind>>> Read for ReadSteps<'_, I> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.next() {
            Some(Ok(bytes)) => {
                buffer[..bytes.len()].copy_from_slice(bytes);
                Ok(bytes.len())
            }
            Some(Err(kind)) => Err(kind.into()),
            None => Ok(0),
        }
    }
}

#[test]
fn closed_reply_channels_and_input_pipe_do_not_prevent_teardown() {
    let (request, query) = mpsc::channel();
    drop(query);
    assert_eq!(
        replay(handshake(SHOW).as_slice(), request),
        [SHOW, MODES].concat()
    );

    let (done, request, reply) = startup::Startup::new();
    request.send(()).unwrap();
    drop(request);
    reply.write(&mut ClosedPipe);
    done.wait();

    let (done, request, reply) = startup::Startup::new();
    request.send(()).unwrap();
    drop(done);
    let mut actual = Vec::new();
    reply.write(&mut actual);
    assert_eq!(actual, term::PRIMARY_DEVICE_ATTRIBUTES.as_bytes());
}

struct ClosedPipe;

impl io::Write for ClosedPipe {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
