#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("Nothing Desktop is a native Windows application.");

mod app;
mod client;
mod hardware;
mod protocol;
mod storage;
mod windows_native;
mod worker;

fn main() {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments.iter().any(|argument| argument == "--hardware" || argument == "--verify-anc-write") {
        #[cfg(windows)]
        unsafe {
            let _ = windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        let verify_anc_write = arguments.iter().any(|argument| argument == "--verify-anc-write");
        if let Err(error) = hardware::run_hardware(verify_anc_write) {
            eprintln!("Nothing Desktop hardware check failed: {error}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(error) = app::run(arguments) {
        eprintln!("Nothing Desktop: {error}");
        std::process::exit(1);
    }
}
