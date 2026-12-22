//! Interactions with Explorer: opening links, file dialogs, message boxes, startup entry, and
//! starting TaskDesk's own processes.

use super::win;
use crate::core::{Error, Link, LinkKind, Result, links};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HWND};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TokenIntegrityLevel,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, ILCreateFromPathW, ILFree, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
    SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Opens a link after an explicit click.
pub fn open_link(owner: HWND, link: &Link) -> Result<()> {
    let target = links::validate(link.kind, &link.target)?;
    match link.kind {
        LinkKind::Url => execute(owner, &target),
        LinkKind::Folder | LinkKind::File => {
            let path = Path::new(&target);
            // Follow the file system, not the stored kind: a "folder" may have been replaced.
            match std::fs::metadata(path) {
                Err(_) => Err(Error::NotFound(format!("“{target}” was not found."))),
                Ok(m) if m.is_dir() => execute(owner, &target),
                Ok(_) if links::is_executable(path) => reveal(path),
                Ok(_) => execute(owner, &target),
            }
        }
    }
}

fn execute(owner: HWND, target: &str) -> Result<()> {
    let target = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        hwnd: owner,
        lpVerb: w!("open"),
        lpFile: PCWSTR(target.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string outlives the call.
    Ok(unsafe { ShellExecuteExW(&mut info) }?)
}

/// Shows a program or script in its folder instead of running it.
fn reveal(path: &Path) -> Result<()> {
    // SAFETY: the item list is created and freed here.
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if item.is_null() {
            return Err(Error::NotFound(format!("“{}” was not found.", path.display())));
        }
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        Ok(result?)
    }
}

pub enum Pick<'a> {
    File,
    Folder,
    OpenJson,
    SaveJson(&'a str),
}

/// A standard file dialog. `None` when the user cancels. The thread must have COM initialised.
pub fn pick(owner: HWND, what: Pick, title: &str) -> Result<Option<PathBuf>> {
    // SAFETY: COM objects are reference counted by the wrappers; the returned string is freed.
    unsafe {
        let dialog: IFileDialog = match what {
            Pick::SaveJson(_) => {
                CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?.into()
            }
            _ => CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?.into(),
        };
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
        dialog.SetTitle(&HSTRING::from(title))?;
        let json = [COMDLG_FILTERSPEC { pszName: w!("TaskDesk export (*.json)"), pszSpec: w!("*.json") }];
        match what {
            Pick::Folder => options |= FOS_PICKFOLDERS,
            Pick::OpenJson => dialog.SetFileTypes(&json)?,
            Pick::SaveJson(name) => {
                options |= FOS_OVERWRITEPROMPT;
                dialog.SetFileTypes(&json)?;
                dialog.SetDefaultExtension(w!("json"))?;
                dialog.SetFileName(&HSTRING::from(name))?;
            }
            Pick::File => {}
        }
        dialog.SetOptions(options)?;
        if let Err(e) = dialog.Show(Some(owner)) {
            let cancelled = windows::Win32::Foundation::ERROR_CANCELLED.to_hresult();
            return if e.code() == cancelled { Ok(None) } else { Err(e.into()) };
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(PathBuf::from(text.map_err(|_| Error::invalid("The path is not valid text."))?)))
    }
}

pub fn message(owner: Option<HWND>, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: both strings outlive the modal call.
    unsafe { MessageBoxW(owner, &HSTRING::from(text), w!("TaskDesk"), style | MB_SETFOREGROUND) }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: PCWSTR = w!("TaskDesk");

fn autostart_command() -> Result<String> {
    Ok(format!("\"{}\" --autostart", std::env::current_exe()?.display()))
}

/// True when Windows starts this copy of TaskDesk at sign-in.
pub fn autostart() -> bool {
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: `size` is the buffer's size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    let text = String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]);
    autostart_command().is_ok_and(|c| c.eq_ignore_ascii_case(&text))
}

pub fn set_autostart(on: bool) -> Result<()> {
    // SAFETY: the value buffer is a null-terminated UTF-16 string and its size is in bytes.
    let status = unsafe {
        if on {
            let value = HSTRING::from(autostart_command()?);
            let bytes = (value.len() + 1) * 2;
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ.0, Some(value.as_ptr().cast()), bytes as u32)
        } else if autostart() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME)
        } else {
            ERROR_SUCCESS
        }
    };
    if status == ERROR_SUCCESS {
        return Ok(());
    }
    Err(Error::System(format!("Windows refused to change the startup entry (error {}).", status.0)))
}

/// Starts another TaskDesk process without a console or inherited handles.
pub fn spawn(args: &[&str]) -> Result<Child> {
    let child = Command::new(std::env::current_exe()?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS.0)
        .spawn()?;
    Ok(child)
}

/// Opens a folder of our own, such as the backups.
pub fn open_folder(path: &Path) -> Result<()> {
    Command::new("explorer.exe").arg(path).creation_flags(CREATE_NO_WINDOW.0).spawn()?;
    Ok(())
}

/// True when Windows runs this process with reduced rights because its folder is labelled as
/// untrusted. Such a process cannot write to %LOCALAPPDATA%.
pub fn is_restricted() -> bool {
    const MEDIUM: u32 = 0x2000;
    let mut buf = [0u64; 16];
    let mut size = 0;
    // SAFETY: the buffer is aligned for TOKEN_MANDATORY_LABEL and larger than any integrity SID.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        if ok.is_err() {
            return false;
        }
        let sid = (*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = *GetSidSubAuthorityCount(sid) - 1;
        *GetSidSubAuthority(sid, u32::from(last)) < MEDIUM
    }
}

pub fn small_icon() -> HICON {
    // SAFETY: no preconditions.
    win::icon(unsafe { GetSystemMetrics(SM_CXSMICON) })
}
