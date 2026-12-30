//! Which downloads to ask about first, and how to show their names.

/// Files that can run commands on a PC when opened, or that hold ones that can.
const PROGRAMS: [&str; 69] = [
    "exe",
    "msi",
    "msp",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "appinstaller",
    "application",
    "com",
    "scr",
    "pif",
    "cpl",
    "msc",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "reg",
    "inf",
    "lnk",
    "url",
    "scf",
    "library-ms",
    "settingcontent-ms",
    "jar",
    "jnlp",
    "dll",
    "sys",
    "xll",
    "chm",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "gadget",
    "diagcab",
    "msu",
    "mst",
    "ws",
    "wsc",
    "sct",
    "vb",
    "psd1",
    "ps1xml",
    "appref-ms",
    "website",
    "rdp",
    "py",
    "pyw",
    "pyz",
    "themepack",
    "deskthemepack",
    "docm",
    "dotm",
    "xlsm",
    "xltm",
    "xlam",
    "pptm",
    "potm",
    "iqy",
    "slk",
];

pub fn is_program(name: &str) -> bool {
    // Windows ignores dots and spaces at the end of a name.
    let name = name.trim_end_matches(['.', ' ']);
    name.rsplit_once('.').is_some_and(|(_, ending)| {
        PROGRAMS
            .iter()
            .any(|program| ending.eq_ignore_ascii_case(program))
    })
}

/// Characters that show nothing, or change the reading order of the others.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{feff}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
}

/// The name as shown in the question. Sites choose it, so characters that change
/// the reading order are removed: they can make `exe.pdf` out of `fdp.exe`. The
/// ending always stays visible, however long the name is.
pub fn shown_name(name: &str) -> String {
    let name: Vec<char> = name.chars().filter(|c| !is_hidden(*c)).collect();
    if name.len() <= 60 {
        return name.into_iter().collect();
    }
    let start: String = name[..30].iter().collect();
    let end: String = name[name.len() - 28..].iter().collect();
    format!("{start}…{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_noticed() {
        for name in [
            "setup.exe",
            "a.pdf.EXE",
            "x.bat. .",
            "photo.scr",
            "a b.Msi",
            "bill.docm",
        ] {
            assert!(is_program(name), "{name}");
        }
        for name in [
            "report.pdf",
            "exe",
            "setup.exe.txt",
            "music.mp3",
            "archive.zip",
            "",
        ] {
            assert!(!is_program(name), "{name}");
        }
    }

    #[test]
    fn names_cannot_mislead() {
        assert_eq!(shown_name("invoice\u{202e}fdp.exe"), "invoicefdp.exe");
        let long = shown_name(&format!("{}.pdf{}.exe", "a".repeat(80), " ".repeat(80)));
        assert!(long.ends_with(".exe") && long.chars().count() < 61);
    }
}
