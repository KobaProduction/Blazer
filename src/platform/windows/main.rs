#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(all(debug_assertions, feature = "demo", any(windows, target_os = "linux")))]
#[path = "native/demo_launch.rs"]
mod demo_launch;

#[cfg(windows)]
fn main() -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    use std::process::ExitCode;
    let mut args = std::env::args_os().skip(1);
    let Some(argument) = args.next() else {
        blazer::run_window(None, recover_proxy_for_window)?;
        return Ok(ExitCode::SUCCESS);
    };
    if argument == "--system-proxy-guard" && args.len() == 0 {
        return Ok(proxy_guard());
    }
    if argument == "--cli" {
        return Ok(run_console(args));
    }
    launch(&argument, args)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(windows)]
fn proxy_guard() -> std::process::ExitCode {
    use std::process::ExitCode;
    match client_core::run_system_proxy_guard() {
        Ok(_) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(windows)]
fn run_console(arguments: std::iter::Skip<std::env::ArgsOs>) -> std::process::ExitCode {
    use std::process::ExitCode;
    attach_parent_console();
    if let Err(error) = client_core::recover_system_proxy() {
        println!("error={error:?}");
        return ExitCode::FAILURE;
    }
    blazer::run_cli(arguments)
}

#[cfg(windows)]
fn launch(
    argument: &std::ffi::OsStr,
    mut arguments: std::iter::Skip<std::env::ArgsOs>,
) -> Result<(), Box<dyn std::error::Error>> {
    use vpn_presentation::localization::{Key, Locale, text};
    if argument == "--version" && arguments.len() == 0 {
        attach_parent_console();
        print_version(text(Locale::Russian, Key::AppName));
        return Ok(());
    }
    #[cfg(all(debug_assertions, feature = "demo"))]
    if argument == "--demo" {
        return demo_launch::run(arguments);
    }
    let import = argument
        .to_str()
        .filter(|uri| vpn_presentation::import::import_link(uri).is_some());
    let Some(import) = import.filter(|_| arguments.next().is_none()) else {
        attach_parent_console();
        return Err("usage: blazer [--version | --cli | blazer://add/{url}]".into());
    };
    blazer::run_window(Some(import), recover_proxy_for_window)?;
    Ok(())
}

#[cfg(windows)]
fn print_version(title: &str) {
    use vpn_application::{
        APP_NIGHTLY, APP_VERSION,
        updates::{compiled_nightly_revision, nightly_version_label},
    };

    match (APP_NIGHTLY, compiled_nightly_revision()) {
        (true, Some(revision)) => {
            println!("{title} {}", nightly_version_label(APP_VERSION, revision))
        }
        _ => println!("{title} {APP_VERSION}"),
    }
}

#[cfg(windows)]
fn recover_proxy_for_window() -> Result<(), Box<dyn std::error::Error>> {
    if let Err(error) = client_core::recover_system_proxy() {
        use vpn_presentation::localization::{Key, Locale, text};
        rfd::MessageDialog::new()
            .set_title(text(Locale::Russian, Key::AppName))
            .set_description(text(Locale::Russian, Key::SystemProxyRestoreFailed))
            .set_level(rfd::MessageLevel::Error)
            .show();
        return Err(format!("Windows proxy recovery failed: {error:?}").into());
    }
    Ok(())
}

#[cfg(windows)]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    let _ = win32console::console::WinConsole::attach_console(ATTACH_PARENT_PROCESS);
}

#[cfg(all(debug_assertions, feature = "demo", target_os = "linux"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments
        .next()
        .is_some_and(|argument| argument == "--demo")
    {
        return demo_launch::run(arguments);
    }
    Err("Build blazer-linux to launch the Linux client".into())
}

#[cfg(not(any(windows, all(debug_assertions, feature = "demo", target_os = "linux"))))]
fn main() -> std::process::ExitCode {
    eprintln!("Build the Blazer package for your operating system.");
    std::process::ExitCode::FAILURE
}
