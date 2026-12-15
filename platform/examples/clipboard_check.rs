//! Manual check: set the clipboard, read it back, restore the old text.
//! `cargo run -p mf-platform --example clipboard_check`

fn main() {
    let cb = match mf_platform::clipboard::Clipboard::open() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot open the clipboard: {e}");
            std::process::exit(1);
        }
    };
    let old = cb.get_text();
    let probe = format!("mukiraflow clipboard check {}", std::process::id());
    let set = cb.set_text(probe.clone());
    let back = cb.get_text();
    println!("set: {set:?}");
    println!(
        "read back matches: {}",
        back.as_deref() == Some(probe.as_str())
    );
    if std::env::args().any(|a| a == "--hold") {
        // Keep serving the clipboard so other programs can paste it.
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    if let Some(t) = old {
        let _ = cb.set_text(t);
        println!("previous clipboard restored");
    }
}
