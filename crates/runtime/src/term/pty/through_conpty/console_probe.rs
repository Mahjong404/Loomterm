use std::{
    io::{self, Read, Write},
    path::Path,
};

use windows_sys::Win32::{
    Foundation::HANDLE,
    System::Console::{
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
        SetConsoleTitleW,
    },
};

use super::{colors, history, metadata, readiness, *};

const SCENARIO: &str = "LOOMTERM_CONPTY_TEST_SCENARIO";

pub(in crate::term::pty) fn launch(
    scenario: &str,
    cwd: &Path,
    extra_argument: Option<&str>,
) -> Launch {
    let exe = std::env::current_exe().unwrap();
    let mut args = vec![
        "--exact".into(),
        "term::pty::through_conpty::console_probe::console_child".into(),
        "--nocapture".into(),
    ];
    if let Some(value) = extra_argument {
        args.extend(["--skip".into(), value.into()]);
    }
    let mut launch =
        crate::term::shell::command(exe.to_str().unwrap(), &args, cwd.to_path_buf()).unwrap();
    launch.env.push((SCENARIO.into(), scenario.into()));
    launch
}

pub(super) fn start(
    scenario: &str,
    size: (usize, usize),
    cell: (u16, u16),
    palette: TerminalPalette,
) -> (Pty, Events) {
    crate::testlog::init();
    let launch = launch(scenario, &std::env::temp_dir(), None);
    let (pty, events) = spawn(&launch, size, cell, RuntimeConfig::default(), palette)
        .expect("native probe starts under the bundled ConPTY");
    eprintln!("ConPTY probe {scenario} started as PID {}", pty.pid);
    (pty, events)
}

#[test]
fn console_child() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let mut console = Console::open();
    console.send("CONSOLE_PROBE_READY\r\n");
    let code = match scenario.as_str() {
        "writer" => {
            console.send("\x1b]7501;state=done:id=job\x07WRITER_READY\r\n");
            assert_eq!(console.read_until(b"g"), "abcg");
            console.send("\x1b[c");
            assert_eq!(
                console.read_until(b"c"),
                alacritty_terminal::term::PRIMARY_DEVICE_ATTRIBUTES
            );
            console.send("\x1b]7501;?\x07");
            assert_eq!(console.read_until(b"\x1b\\"), crate::term::status::REPLY);
            console.next();
            console.send("\x1b[?2026hWRITER_FINAL\r\n");
            0
        }
        "writer-block" => {
            console.send("WRITER_READY\r\n");
            std::thread::sleep(Duration::from_secs(30));
            1
        }
        "colors" => colors::child(&mut console, false),
        "colors-other" => colors::child(&mut console, true),
        "history" => history::child(&mut console),
        "readiness" => readiness::child(&mut console),
        "metadata" => metadata::child(&mut console),
        "metadata-other" => {
            console.title("other-runtime");
            console.next();
            0
        }
        "dimensions" => {
            for stage in 0..3 {
                if stage != 0 {
                    console.next();
                }
                console.send("\x1b[c\x1b[18t\x1b[14t\x1b[16t");
                let replies = [b"c", b"t", b"t", b"t"]
                    .map(|end| console.read_until(end).replace('\x1b', "^"));
                console.title(&format!("runtime-{stage}: {}", replies.join(" ")));
            }
            0
        }
        "launch" => {
            assert_eq!(
                std::env::args().next_back().unwrap(),
                std::env::var("LOOMTERM_ARG").unwrap()
            );
            assert_eq!(
                std::fs::read_to_string("cwd marker.txt").unwrap(),
                "isolated runtime cwd"
            );
            assert_eq!(std::env::var("LOOMTERM_TEST_VALUE").unwrap(), "effective");
            assert_eq!(std::env::var("TERM").unwrap(), "xterm-256color");
            console.send("HEADLESS_ARGUMENTS_OK\r\n");
            19
        }
        _ => panic!("unknown ConPTY probe {scenario}"),
    };
    console.restore_modes().unwrap();
    std::process::exit(code);
}

pub(super) struct Console {
    input: io::StdinLock<'static>,
    output: io::StdoutLock<'static>,
    initial_modes: Option<[(HANDLE, u32); 2]>,
}

impl Console {
    fn open() -> Self {
        // The process owns these standard console handles. Win32 borrows them for each call.
        let initial_modes = unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            let output = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut input_mode = 0;
            let mut output_mode = 0;
            check(GetConsoleMode(input, &mut input_mode));
            check(GetConsoleMode(output, &mut output_mode));
            [(input, input_mode), (output, output_mode)]
        };
        let console = Self {
            input: io::stdin().lock(),
            output: io::stdout().lock(),
            initial_modes: Some(initial_modes),
        };
        let [(input, _), (output, output_mode)] = initial_modes;
        unsafe {
            check(SetConsoleMode(input, ENABLE_VIRTUAL_TERMINAL_INPUT));
            check(SetConsoleMode(
                output,
                output_mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
            ));
        }
        console
    }

    // A probe running as a shell command returns control of the console to that shell.
    fn restore_modes(&mut self) -> io::Result<()> {
        let Some(modes) = self.initial_modes.take() else {
            return Ok(());
        };
        let [input, output] = modes.map(|(handle, mode)| {
            if unsafe { SetConsoleMode(handle, mode) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
        input.and(output)
    }

    pub(super) fn send(&mut self, text: &str) {
        self.output.write_all(text.as_bytes()).unwrap();
        self.output.flush().unwrap();
    }

    pub(super) fn title(&mut self, title: &str) {
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        // The UTF-16 string is null terminated and lives through the call.
        check(unsafe { SetConsoleTitleW(title.as_ptr()) });
    }

    pub(super) fn next(&mut self) {
        let mut byte = [0];
        self.input.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"g");
    }

    pub(super) fn read_until(&mut self, end: &[u8]) -> String {
        let mut reply = Vec::new();
        for _ in 0..128 {
            let mut byte = [0];
            self.input.read_exact(&mut byte).unwrap();
            reply.push(byte[0]);
            if reply.ends_with(end) {
                return String::from_utf8(reply).unwrap();
            }
        }
        panic!(
            "unexpected ConPTY reply: {:?}",
            String::from_utf8_lossy(&reply)
        );
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.restore_modes();
    }
}

fn check(result: i32) {
    assert_ne!(result, 0, "console API: {}", io::Error::last_os_error());
}
