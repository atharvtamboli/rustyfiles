//! For the isolated Windows smoke test only. Accepts explicit fixture handles.
use rf_win::dock::{hyperfloat::{Edge, HyperFloat, Labels, Options, shortcut_failed}, winops::WinRef};
use std::{io::{self, BufRead}, time::Duration};

fn main() {
    let windows: Vec<_> = std::env::args().skip(1)
        .map(|arg| WinRef::of(arg.parse().unwrap()).expect("fixture window")).collect();
    assert!((1..=5).contains(&windows.len()));
    let opts = Options {
        hover: true, retract: false, hover_delay: Duration::from_millis(200),
        retract_delay: Duration::from_millis(800), animation: Duration::from_millis(260),
        size: 40, bubble_size: 52, edge: Edge::Right, bar: true, pin: false, magnet: true,
        stack: true, remember: true, opacity: 100, inactive: 95, width: 30, height: 45,
        exclude: String::new(), shortcut: "Ctrl+Alt+F".into(), yield_fullscreen: true,
    };
    let host = HyperFloat::start(opts.clone(), Labels {
        controls: ["Close", "Collapse", "Restore"],
        title: "HyperFloat", expand: "Open", tuck: "Tuck", pin: "Pin", unpin: "Unpin",
        opposite: "Move", restore: "Restore",
    }).unwrap();
    for window in windows { host.open(window); }
    // Readiness is signalled by the driver after it has seen all five windows.
    // A Windows PowerShell StreamWriter may send a UTF-8 preamble on the first line.
    for line in io::stdin().lock().lines() {
        match line.unwrap().trim_start_matches('\u{feff}') {
            "disable" => host.configure(None),
            "retract" => host.configure(Some(Options { retract: true, ..opts.clone() })),
            "manual" => host.configure(Some(opts.clone())),
            "status" => {
                use std::io::Write;
                println!("shortcut_failed={}", shortcut_failed());
                io::stdout().flush().unwrap();
            }
            _ => break,
        }
    }
    host.stop();
}
