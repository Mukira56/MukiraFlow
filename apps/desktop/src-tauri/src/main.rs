// Release builds are GUI-subsystem binaries: no console window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    mukiraflow_desktop_lib::run();
}
