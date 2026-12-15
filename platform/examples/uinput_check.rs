//! Manual hardware check for the Linux injector (see docs/TESTING.md).
//!
//! Creates the virtual devices, waits for the compositor to pick them up,
//! then moves the pointer to each point given on the command line (default:
//! the desktop centre), pausing so an observer or script can read the
//! cursor position. Never clicks or types.
//!
//! `cargo run -p mf-platform --example uinput_check -- 100,100 900,500`

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use mf_platform::input::Injector;
    use mf_platform::input::linux_desktop;
    use mf_platform::input::uinput::UinputInjector;
    use mf_protocol::Point;
    use std::time::Duration;

    let desktop = linux_desktop::detect().unwrap_or(mf_protocol::Rect::new(0, 0, 1920, 1080));
    println!("desktop {desktop:?}");
    let mut inj = UinputInjector::new(desktop)?;
    // libinput/compositor need a moment to open a new device.
    std::thread::sleep(Duration::from_millis(1500));
    let mut points: Vec<Point> = std::env::args()
        .skip(1)
        .filter_map(|a| {
            let (x, y) = a.split_once(',')?;
            Some(Point::new(x.parse().ok()?, y.parse().ok()?))
        })
        .collect();
    if points.is_empty() {
        points.push(Point::new(
            desktop.x + desktop.w / 2,
            desktop.y + desktop.h / 2,
        ));
    }
    for p in points {
        inj.move_to(p)?;
        println!("moved {} {}", p.x, p.y);
        std::thread::sleep(Duration::from_millis(700));
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux only");
}
