//! Acceptance probe for the Windows pointer path (`InputBackend::mouse_move`).
//!
//! Places the cursor at a known screen position, replays a fixed touchpad
//! delta a number of times through the production backend, and prints the
//! observed cursor position after every step. On Windows the final position
//! must equal start + steps × (dx, dy) exactly: the SetCursorPos path moves
//! in whole screen pixels with no 0..65535 round-trip to lose or oscillate
//! small deltas. Run it inside the interactive session (scheduled task);
//! session 0 has its own invisible desktop.
//!
//! Usage: cursor_probe <x> <y> <dx> <dy> <steps> [delay_ms]

#[cfg(target_os = "windows")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 5 {
        eprintln!("usage: cursor_probe <x> <y> <dx> <dy> <steps> [delay_ms]");
        std::process::exit(2);
    }
    let x: i32 = args[0].parse().unwrap();
    let y: i32 = args[1].parse().unwrap();
    let dx: i16 = args[2].parse().unwrap();
    let dy: i16 = args[3].parse().unwrap();
    let steps: usize = args[4].parse().unwrap();
    let delay: u64 = args
        .get(5)
        .map(|value| value.parse().unwrap())
        .unwrap_or(15);

    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};

    let backend = palmpad_input::platform_backend();
    println!("backend: {}", backend.name());

    let mut point = POINT { x: 0, y: 0 };
    unsafe {
        if SetCursorPos(x, y) == 0 {
            eprintln!("SetCursorPos failed");
            std::process::exit(1);
        }
        GetCursorPos(&mut point);
    }
    println!("start {} {}", point.x, point.y);

    for step in 1..=steps {
        if let Err(error) = backend.mouse_move(dx, dy) {
            eprintln!("mouse_move failed at step {step}: {error}");
            std::process::exit(1);
        }
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        unsafe { GetCursorPos(&mut point) };
        println!("step {step} {} {}", point.x, point.y);
    }
    let expect_x = x + i32::from(dx) * steps as i32;
    let expect_y = y + i32::from(dy) * steps as i32;
    println!(
        "expected {} {} | final {} {}",
        expect_x, expect_y, point.x, point.y
    );
    let ok = point.x == expect_x && point.y == expect_y;
    println!("result {}", if ok { "PASS" } else { "FAIL" });
    std::process::exit(if ok { 0 } else { 1 });
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!(
        "cursor_probe is a Windows acceptance probe; build with --target x86_64-pc-windows-gnu"
    );
}
