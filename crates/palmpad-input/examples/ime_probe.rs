//! Temporary manual probe: inject an IME sequence into the focused window.
//!
//! Usage: `cargo run -p palmpad-input --example ime_probe -- <step>...`
//! Steps: `ctrl-space`, `ctrl-s`, `space`, `return`, or literal ASCII text.

use palmpad_input::{platform_backend, TextMode};

fn main() {
    let backend = platform_backend();
    for step in std::env::args().skip(1) {
        let result = match step.as_str() {
            "ctrl-space" => backend.inject_key("space", 1),
            "ctrl-s" => backend.inject_key("s", 1),
            "space" => backend.inject_key("space", 0),
            "return" => backend.inject_key("enter", 0),
            text => backend.inject_text(text, TextMode::Type),
        };
        if let Err(error) = result {
            eprintln!("{step}: {error}");
            std::process::exit(1);
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
}
