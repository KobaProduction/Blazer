#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod catalog;
#[cfg(target_os = "linux")]
mod runtime_socket;
#[cfg(target_os = "linux")]
mod updates;

#[cfg(target_os = "linux")]
const USAGE: &str =
    "usage: blazer-linux [--version | --help | --cli runtime <command> | blazer://add/{url}]";

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let Some(argument) = args.next() else {
        return app::run(None);
    };
    if argument == "--cli" && args.next().as_deref() == Some(std::ffi::OsStr::new("runtime")) {
        return runtime_socket::command(args);
    }
    if argument == "--cli" || args.next().is_some() {
        return Err(USAGE.into());
    }
    handle_argument(&argument)
}
#[cfg(target_os = "linux")]
fn handle_argument(argument: &std::ffi::OsStr) -> Result<(), Box<dyn std::error::Error>> {
    match argument.to_str() {
        Some("-V" | "--version") => {
            println!("{}", updates::version_line()?);
            return Ok(());
        }
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => {}
    }
    let import = argument
        .to_str()
        .and_then(vpn_presentation::import::import_link)
        .ok_or(USAGE)?;
    app::run(Some(import.into_owned()))
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("blazer-linux requires Linux");
    std::process::ExitCode::FAILURE
}
