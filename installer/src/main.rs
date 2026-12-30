//! Installs Quoll for the current user. It needs no administrator rights, and
//! only touches the user's own folders and registry.
//!
//!   quoll-setup.exe              asks, installs, then opens Quoll
//!   quoll-setup.exe /quiet       installs without asking
//!   uninstall.exe /uninstall     the same program, run from Windows Settings
#![windows_subsystem = "windows"]

use std::{
    env, fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                IPersistFile,
            },
            Registry::*,
        },
        UI::{
            Shell::{IShellLinkW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellLink},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, Interface, PCWSTR, w},
};

const QUOLL: &[u8] = include_bytes!(env!("QUOLL_EXE"));
const LICENCES: &str = include_str!("../../LICENCES.txt");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const UNINSTALL_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Quoll");
/// What Windows needs to offer Quoll as the default browser.
const PAGE_KEY: PCWSTR = w!(r"Software\Classes\QuollPage");
const BROWSER_KEY: PCWSTR = w!(r"Software\Clients\StartMenuInternet\Quoll");
const APPS_KEY: PCWSTR = w!(r"Software\RegisteredApplications");
const ENGINE_KEY: &str = r"Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
const ENGINE_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

struct Places {
    folder: PathBuf,
    shortcut: PathBuf,
    data: PathBuf,
}

impl Places {
    fn find() -> io::Result<Self> {
        let folder = |name| {
            let path = env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute());
            path.ok_or_else(|| io::Error::other(format!("Windows did not say where {name} is")))
        };
        let local = folder("LOCALAPPDATA")?;
        Ok(Self {
            folder: local.join(r"Programs\Quoll"),
            data: local.join("Quoll"),
            shortcut: folder("APPDATA")?.join(r"Microsoft\Windows\Start Menu\Programs\Quoll.lnk"),
        })
    }
}

fn main() {
    let asked = |wanted: &str| env::args().skip(1).any(|a| a.eq_ignore_ascii_case(wanted));
    let quiet = asked("/quiet");
    let result = Places::find().and_then(|places| {
        if asked("/uninstall") {
            uninstall(&places, quiet)
        } else {
            install(&places, quiet)
        }
    });
    if let Err(error) = result {
        if !quiet {
            say(&format!("Setup could not finish.\n\n{error}"), MB_ICONERROR);
        }
        std::process::exit(1);
    }
}

fn install(places: &Places, quiet: bool) -> io::Result<()> {
    let text = format!("Install Quoll {VERSION} for you on this PC?");
    if !quiet && say(&text, MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
        return Ok(());
    }
    if !engine_installed() {
        return Err(io::Error::other(format!(
            "Quoll needs Microsoft's WebView2, which is missing here. Get it from {ENGINE_PAGE}, then run this again."
        )));
    }
    fs::create_dir_all(&places.folder)?;
    let quoll = places.folder.join("quoll.exe");
    let remover = places.folder.join("uninstall.exe");
    // Windows will not overwrite a program that is running, but it can be moved
    // aside. An open Quoll carries on, and the next start is the new one.
    let old = places.folder.join("quoll.old.exe");
    let _ = fs::remove_file(&old);
    if quoll.exists() {
        // This fails if two copies are open: one from before the last update too.
        fs::rename(&quoll, &old)
            .map_err(|_| io::Error::other("Quoll is still open. Close it and try again."))?;
    }
    if let Err(error) = fs::write(&quoll, QUOLL) {
        let _ = fs::remove_file(&quoll);
        let _ = fs::rename(&old, &quoll); // put the working version back
        return Err(error);
    }
    let _ = fs::remove_file(&old); // fails while it runs, and is tried again next time
    fs::write(places.folder.join("LICENCES.txt"), LICENCES)?;
    let me = env::current_exe()?;
    if me != remover {
        fs::copy(me, &remover)?;
    }
    make_shortcut(&places.shortcut, &quoll)?;
    register(places, &quoll, &remover)?;
    register_browser(&quoll)?;
    if quiet {
        return Ok(());
    }
    // Starting Quoll now would only bring the old version forward.
    if old.exists() {
        let text =
            format!("Quoll {VERSION} is installed. Close Quoll and open it again to use it.");
        say(&text, MB_OK | MB_ICONINFORMATION);
    } else {
        Command::new(&quoll).spawn()?;
    }
    Ok(())
}

fn uninstall(places: &Places, quiet: bool) -> io::Result<()> {
    let text = "Remove Quoll from this PC?";
    if !quiet && say(text, MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
        return Ok(());
    }
    for name in ["quoll.exe", "quoll.old.exe"] {
        match fs::remove_file(places.folder.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(io::Error::other(
                    "Quoll is still open. Close it and try again.",
                ));
            }
            _ => {}
        }
    }
    let _ = fs::remove_file(places.folder.join("LICENCES.txt"));
    let _ = fs::remove_file(&places.shortcut);
    unsafe {
        for key in [UNINSTALL_KEY, PAGE_KEY, BROWSER_KEY] {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, key);
        }
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPS_KEY, w!("Quoll"));
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
    // This program cannot delete itself while it runs, so it moves to the
    // temporary folder, which Windows cleans up.
    let aside = env::temp_dir().join(format!("quoll-uninstall-{}.exe", std::process::id()));
    let _ = fs::rename(places.folder.join("uninstall.exe"), aside);
    // Only removes the folder if nothing else is in it.
    let _ = fs::remove_dir(&places.folder);
    let text = "Quoll has been removed.\n\nAlso delete your bookmarks, settings, open tabs and website logins? This cannot be undone.";
    let buttons = MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION;
    if !quiet && places.data.exists() && say(text, buttons) == IDYES {
        fs::remove_dir_all(&places.data)?;
    }
    Ok(())
}

fn say(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Quoll"), style) }
}

/// Windows 11 comes with the engine, but some older PCs do not have it.
fn engine_installed() -> bool {
    let places = [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\"),
        (HKEY_CURRENT_USER, r"Software\"),
    ];
    places.iter().any(|(root, start)| {
        let key = HSTRING::from(format!("{start}{ENGINE_KEY}"));
        let mut text = [0u16; 64];
        let mut size = size_of_val(&text) as u32;
        let found = unsafe {
            let into = Some(text.as_mut_ptr().cast());
            RegGetValueW(
                *root,
                &key,
                w!("pv"),
                RRF_RT_REG_SZ,
                None,
                into,
                Some(&mut size),
            )
        };
        let version = String::from_utf16_lossy(&text);
        let version = version.trim_end_matches('\0');
        found.is_ok() && !version.is_empty() && version != "0.0.0.0"
    })
}

fn make_shortcut(shortcut: &Path, quoll: &Path) -> io::Result<()> {
    if let Some(folder) = shortcut.parent() {
        fs::create_dir_all(folder)?;
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(quoll))?;
        link.SetDescription(w!("A small, fast browser"))?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(shortcut), true)?;
    }
    Ok(())
}

/// Lists Quoll in Settings, under Installed apps.
fn register(places: &Places, quoll: &Path, remover: &Path) -> io::Result<()> {
    let set_text = |name: PCWSTR, value: &std::ffi::OsStr| {
        let value: Vec<u16> = value.encode_wide().chain([0]).collect();
        let size = (value.len() * 2) as u32;
        let data = Some(value.as_ptr().cast());
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, UNINSTALL_KEY, name, REG_SZ.0, data, size) }
            .ok()
    };
    let set_number = |name: PCWSTR, value: u32| {
        let data = Some((&raw const value).cast());
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, UNINSTALL_KEY, name, REG_DWORD.0, data, 4) }
            .ok()
    };
    let remove = format!("\"{}\" /uninstall", remover.display());
    set_text(w!("DisplayName"), "Quoll".as_ref())?;
    set_text(w!("DisplayVersion"), VERSION.as_ref())?;
    set_text(w!("DisplayIcon"), quoll.as_os_str())?;
    set_text(w!("InstallLocation"), places.folder.as_os_str())?;
    set_text(w!("UninstallString"), remove.as_ref())?;
    set_text(
        w!("QuietUninstallString"),
        format!("{remove} /quiet").as_ref(),
    )?;
    set_number(w!("EstimatedSize"), (QUOLL.len() / 1024) as u32)?;
    set_number(w!("NoModify"), 1)?;
    set_number(w!("NoRepair"), 1)?;
    Ok(())
}

/// Lets the user pick Quoll for web links in the Windows settings. This only
/// offers it: the default browser stays as it is.
fn register_browser(quoll: &Path) -> io::Result<()> {
    let set = |key: PCWSTR, under: &str, name: &str, value: &str| {
        let key = HSTRING::from(format!("{}{under}", unsafe { key.display() }));
        let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
        let size = (value.len() * 2) as u32;
        let data = Some(value.as_ptr().cast());
        let name = HSTRING::from(name);
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, REG_SZ.0, data, size) }.ok()
    };
    let program = quoll.display();
    let icon = format!("{program},0");
    set(PAGE_KEY, "", "", "Web page")?;
    set(PAGE_KEY, "", "URL Protocol", "")?;
    set(PAGE_KEY, r"\DefaultIcon", "", &icon)?;
    let open = format!("\"{program}\" \"%1\"");
    set(PAGE_KEY, r"\shell\open\command", "", &open)?;

    set(BROWSER_KEY, "", "", "Quoll")?;
    set(BROWSER_KEY, r"\DefaultIcon", "", &icon)?;
    let start = format!("\"{program}\"");
    set(BROWSER_KEY, r"\shell\open\command", "", &start)?;
    let about = r"\Capabilities";
    set(BROWSER_KEY, about, "ApplicationName", "Quoll")?;
    set(BROWSER_KEY, about, "ApplicationIcon", &icon)?;
    let text = "A small, fast browser";
    set(BROWSER_KEY, about, "ApplicationDescription", text)?;
    set(
        BROWSER_KEY,
        r"\Capabilities\StartMenu",
        "StartMenuInternet",
        "Quoll",
    )?;
    for kind in ["http", "https"] {
        set(
            BROWSER_KEY,
            r"\Capabilities\URLAssociations",
            kind,
            "QuollPage",
        )?;
    }
    let place = r"Software\Clients\StartMenuInternet\Quoll\Capabilities";
    set(APPS_KEY, "", "Quoll", place)?;
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}
