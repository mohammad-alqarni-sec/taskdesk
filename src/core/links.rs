//! Validation of attached targets. A link is data: it is opened only by an explicit click,
//! and anything Windows would execute is refused.

use crate::core::{Error, LinkKind, Result};
use std::path::{Component, Path, Prefix};

/// File types that run code when opened through the shell.
const EXECUTABLE: &[&str] = &[
    "exe",
    "com",
    "scr",
    "pif",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "ps1xml",
    "psc1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "wsc",
    "sct",
    "hta",
    "msi",
    "msp",
    "mst",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "appinstaller",
    "application",
    "appref-ms",
    "cpl",
    "msc",
    "reg",
    "inf",
    "lnk",
    "url",
    "scf",
    "library-ms",
    "search-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "gadget",
    "jar",
    "py",
    "pyw",
    "pyz",
    "pyzw",
    "rb",
    "pl",
    "sh",
    "chm",
    "hlp",
    "xbap",
    "xll",
    "wll",
    "ade",
    "adp",
    "mde",
    "diagcab",
    "theme",
    "themepack",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "dll",
    "ocx",
    "sys",
    "drv",
    "job",
    "rdp",
    "website",
    "mcl",
    "ws",
    "vb",
];

pub fn is_executable(path: &Path) -> bool {
    // Windows ignores trailing dots and spaces, and ':' introduces an alternate stream.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = name.split(':').next().unwrap_or_default().trim_end_matches(['.', ' ']).to_lowercase();
    match name.rsplit_once('.') {
        Some((_, ext)) => EXECUTABLE.contains(&ext) || ext.starts_with('{'),
        None => false,
    }
}

/// Checks and normalises a target before it is stored.
pub fn validate(kind: LinkKind, target: &str) -> Result<String> {
    let target = target.trim().trim_matches('"').trim();
    if target.is_empty() {
        return Err(Error::invalid("The link is empty."));
    }
    if target.chars().any(char::is_control) || target.chars().count() > 2048 {
        return Err(Error::invalid("The link contains unsupported characters or is too long."));
    }
    match kind {
        LinkKind::Url => {
            let lower = target.to_ascii_lowercase();
            let host = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
            match host {
                Some(h) if !h.is_empty() && !h.starts_with('/') && !target.contains([' ', '"', '<', '>']) => {
                    Ok(target.to_owned())
                }
                _ => Err(Error::invalid("Only http:// and https:// addresses can be attached.")),
            }
        }
        LinkKind::File | LinkKind::Folder => {
            let path = Path::new(target);
            match path.components().next() {
                Some(Component::Prefix(p)) => match p.kind() {
                    Prefix::Disk(_) if path.has_root() => {}
                    // Opening a UNC path sends the user's credentials to that server.
                    Prefix::UNC(..) | Prefix::VerbatimUNC(..) => {
                        return Err(Error::invalid(
                            "Network paths are not supported. Map the share to a drive letter.",
                        ));
                    }
                    _ => return Err(Error::invalid("Use a full path such as C:\\Folder\\File.pdf.")),
                },
                _ => return Err(Error::invalid("Use a full path such as C:\\Folder\\File.pdf.")),
            }
            Ok(target.to_owned())
        }
    }
}

/// Short name shown for a link without a label.
pub fn default_label(kind: LinkKind, target: &str) -> String {
    match kind {
        LinkKind::Url => {
            let rest = target.split_once("://").map_or(target, |(_, r)| r);
            rest.split(['/', '?', '#']).next().unwrap_or(rest).to_owned()
        }
        LinkKind::File | LinkKind::Folder => {
            Path::new(target).file_name().map_or_else(|| target.to_owned(), |n| n.to_string_lossy().into_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_arabic_paths_and_spaces() {
        assert_eq!(validate(LinkKind::Folder, "\"C:\\ملفات العمل\\تقرير\"").unwrap(), "C:\\ملفات العمل\\تقرير");
        assert!(validate(LinkKind::Url, "https://example.com/مسار?q=1").is_ok());
    }

    #[test]
    fn refuses_other_schemes_and_network_paths() {
        for u in ["javascript:alert(1)", "file:///c:/x", "ms-settings:", "http://", "https:///x", "https://a b"] {
            assert!(validate(LinkKind::Url, u).is_err(), "{u}");
        }
        for p in ["\\\\server\\share", "relative\\x", "C:relative", "\\\\?\\UNC\\s\\x", "\\\\.\\COM1"] {
            assert!(validate(LinkKind::File, p).is_err(), "{p}");
        }
    }

    #[test]
    fn recognises_executables_in_disguise() {
        for p in ["C:\\a\\x.EXE", "C:\\a\\x.ps1.", "C:\\a\\x.bat ", "C:\\a\\doc.pdf.lnk", "C:\\a\\x.js:stream"] {
            assert!(is_executable(Path::new(p)), "{p}");
        }
        for p in ["C:\\a\\study.html", "C:\\a\\report.pdf", "C:\\a\\folder"] {
            assert!(!is_executable(Path::new(p)), "{p}");
        }
    }
}
