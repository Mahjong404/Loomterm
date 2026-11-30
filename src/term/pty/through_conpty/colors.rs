use alacritty_terminal::vte::ansi::Rgb;

use super::{
    lifecycle::{grid_contains, isolated, until},
    *,
};
use crate::term::State;

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -Name K -Namespace W -MemberDefinition '
[DllImport("kernel32.dll")] public static extern IntPtr GetStdHandle(int n);
[DllImport("kernel32.dll")] public static extern bool SetConsoleMode(IntPtr h, uint m);'
if (-not [W.K]::SetConsoleMode([W.K]::GetStdHandle(-10), 0x200)) { exit 31 }
$e = [char]27
$b = [char]7
$st = "$e\"
function Send([string]$sequence) { [Console]::Out.Write($sequence) }
function Check([string]$payload, [string]$end = "$b") {
    $reply = ''
    for ($i = 0; $i -lt 64; $i++) {
        $c = [Console]::In.Read()
        if ($c -lt 0) { throw 'color reply ended early' }
        $reply += [char]$c
        if ($reply.EndsWith("$b") -or $reply.EndsWith($st)) { break }
    }
    if ($reply -cne "$($e)]$payload$end") {
        throw "expected $payload, received $($reply.Replace("$e", '^'))"
    }
}
function Next-Stage { if ([Console]::In.Read() -ne [int][char]'g') { exit 32 } }
Send "$($e)]4;1;?;196;?;244;?$b$($e)]10;?;?;?$st"
Check "4;1;rgb:INITIAL"
Check '4;196;rgb:ffff/0000/0000'
Check '4;244;rgb:8080/8080/8080'
Check '10;rgb:1212/3434/5656' $st
Check '11;rgb:2121/4343/6565' $st
Check '12;rgb:7777/8888/9999' $st
[Console]::Title = 'color-ready'
[Console]::Out.WriteLine('COLOR_READY')
Next-Stage
Send ("$($e)]7501;state=done:id=colors$b" +
    "$($e)]4;1;#abcdef$b$($e)]4;1;?$b$($e)]4;1;#010203$b$($e)]4;1;?$b" +
    "$($e)]104;1$b$($e)]4;1;?$b" +
    "$($e)]10;#223344$b$($e)]11;#334455$b$($e)]12;#445566$b$($e)]10;?;?;?$b")
Check '4;1;rgb:abab/cdcd/efef'
Check '4;1;rgb:0101/0202/0303'
Check "4;1;rgb:INITIAL"
Check '10;rgb:2222/3333/4444'
Check '11;rgb:3333/4444/5555'
Check '12;rgb:4444/5555/6666'
[Console]::Out.WriteLine('COLOR_OVERRIDE')
Next-Stage
Send "$($e)]10;?;?;?$b$($e)]110$b$($e)]111$b$($e)]112$b$($e)]10;?;?;?$b"
Check '10;rgb:2222/3333/4444'
Check '11;rgb:3333/4444/5555'
Check '12;rgb:4444/5555/6666'
Check '10;rgb:aaaa/bbbb/cccc'
Check '11;rgb:2121/4343/6565'
Check '12;rgb:7777/8888/9999'
Send "$($e)]4;1;"
[Console]::Out.Flush()
Start-Sleep -Milliseconds 100
Send "?$st"
Check '4;1;rgb:dddd/eeee/ffff' $st
[Console]::Out.WriteLine('COLOR_BURST')
for ($i = 0; $i -lt 128; $i++) {
    Send "$($e)]4;1;?$b"
    Check '4;1;rgb:dddd/eeee/ffff'
}
[Console]::Out.WriteLine('COLOR_FINAL')
Next-Stage
exit 23
"#;

#[test]
fn windows_headless_color_replies_follow_the_vt_stream() {
    isolated(
        "term::pty::through_conpty::colors::windows_headless_color_replies_follow_the_vt_stream",
        || {
            let color = |r, g, b| Rgb { r, g, b };
            let size = (80, 24);
            let cell = (8, 16);
            let mut first = TerminalPalette {
                foreground: color(0x12, 0x34, 0x56),
                background: color(0x21, 0x43, 0x65),
                cursor: color(0x77, 0x88, 0x99),
                ..TerminalPalette::default()
            };
            first.ansi[1] = color(0x11, 0x22, 0x33);
            let initial = SCRIPT.replace("INITIAL", "1111/2222/3333");
            let (mut pty, mut events) = start_powershell_with_palette(&initial, size, cell, first);
            let mut other = first;
            other.ansi[1] = color(0x44, 0x55, 0x66);
            let (startup, _) = SCRIPT.split_once("Next-Stage\nSend (").unwrap();
            let alternate = startup.replace("INITIAL", "4444/5555/6666")
                + r#"
Next-Stage
for ($i = 0; $i -lt 512; $i++) {
    Send "$($e)]4;1;?$b"
    Check '4;1;rgb:4444/5555/6666'
    if ($i -eq 0) { [Console]::Out.WriteLine('COLOR_STOP_DURING_QUERIES') }
}
Next-Stage
"#;
            let (other, _) = start_powershell_with_palette(&alternate, size, cell, other);

            until("the first color replies and the forwarded title", || {
                while let Ok(event) = events.try_recv() {
                    if matches!(event, PtyEvent::Title(title) if &*title == "color-ready") {
                        return true;
                    }
                }
                false
            });
            until("the second Runtime's independent first replies", || {
                grid_contains(&other, "COLOR_READY")
            });
            other.write(&b"g"[..]);
            until("the second Runtime starts repeated queries", || {
                grid_contains(&other, "COLOR_STOP_DURING_QUERIES")
            });
            assert!(other.stop());
            assert_eq!(
                other.wait_for_shutdown(Duration::from_secs(12)),
                Some(ShutdownOutcome::Stopped),
            );
            assert_eq!(other.update_palette(first), ConfigUpdate::Stopping);

            pty.write(&b"g"[..]);
            until("ordered color replies while the receiver is paused", || {
                grid_contains(&pty, "COLOR_OVERRIDE")
            });
            drop(events);
            assert_eq!(pty.update_palette(first), ConfigUpdate::Unchanged);
            first.ansi[1] = color(0xdd, 0xee, 0xff);
            first.foreground = color(0xaa, 0xbb, 0xcc);
            assert_eq!(pty.update_palette(first), ConfigUpdate::Applied);
            pty.resize((92, 27), (10, 20));
            assert_eq!(
                pty.update_config(RuntimeConfig {
                    scrollback: 41,
                    ..RuntimeConfig::default()
                }),
                ConfigUpdate::Applied,
            );
            pty.write(&b"g"[..]);
            until("queries span a split VT sequence", || {
                grid_contains(&pty, "COLOR_BURST")
            });
            for value in 0..32 {
                first.cursor.r = value;
                assert_eq!(pty.update_palette(first), ConfigUpdate::Applied);
            }
            until("the child reads every reply in the burst", || {
                grid_contains(&pty, "COLOR_FINAL")
            });
            pty.write(&b"g"[..]);
            let result = pty.wait_for_shutdown(Duration::from_secs(20));
            let Some(ShutdownOutcome::Exited(Some(status))) = result else {
                panic!("color reply program did not exit: {result:?}");
            };
            assert_eq!(status.code(), Some(23));
            assert!(grid_contains(&pty, "COLOR_FINAL"));
            pty.with_metadata(|metadata| {
                assert_eq!(
                    metadata
                        .records
                        .shown()
                        .map(|(id, record)| (id, record.state)),
                    Some(("colors", State::Done)),
                );
            });
        },
    );
}
