//! The kinds of files the New menu can create, each with content that programs can open.

mod office;
mod other;
mod zip;

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

/// What a new file contains.
enum Content {
    Text(&'static str),
    /// Text that can be started like a program.
    Script(&'static str),
    Made(fn() -> Vec<u8>),
}

pub struct FileType {
    pub label: &'static str,
    pub extension: &'static str,
    content: Content,
}

pub struct FileGroup {
    pub label: &'static str,
    pub icon: &'static str,
    pub types: &'static [FileType],
}

const fn text(label: &'static str, extension: &'static str, content: &'static str) -> FileType {
    FileType {
        label,
        extension,
        content: Content::Text(content),
    }
}

const fn script(label: &'static str, extension: &'static str, content: &'static str) -> FileType {
    FileType {
        label,
        extension,
        content: Content::Script(content),
    }
}

const fn made(label: &'static str, extension: &'static str, make: fn() -> Vec<u8>) -> FileType {
    FileType {
        label,
        extension,
        content: Content::Made(make),
    }
}

const HTML_PAGE: &str = "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>New page</title>\n</head>\n<body>\n</body>\n</html>\n";
const XML_DOCUMENT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<root>\n</root>\n";
const SVG_DRAWING: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"600\" viewBox=\"0 0 800 600\">\n</svg>\n";
const LATEX_DOCUMENT: &str = "\\documentclass{article}\n\\begin{document}\n\n\\end{document}\n";
const RICH_TEXT: &str = "{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Liberation Sans;}}\\f0\\fs22\\par}\n";
const C_PROGRAM: &str = "#include <stdio.h>\n\nint main(void) {\n    return 0;\n}\n";
const CPP_PROGRAM: &str = "#include <iostream>\n\nint main() {\n    return 0;\n}\n";
const CSHARP_PROGRAM: &str = "using System;\n\nclass Program\n{\n    static void Main()\n    {\n    }\n}\n";
const JAVA_PROGRAM: &str = "class Main {\n    public static void main(String[] args) {\n    }\n}\n";
const GO_PROGRAM: &str = "package main\n\nfunc main() {\n}\n";
const CALENDAR: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ntrwm//New file//EN\r\nEND:VCALENDAR\r\n";
const CONTACT: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:;;;;\r\nFN:New contact\r\nEND:VCARD\r\n";
const JUPYTER_NOTEBOOK: &str = "{\n \"cells\": [],\n \"metadata\": {},\n \"nbformat\": 4,\n \"nbformat_minor\": 5\n}\n";

pub const GROUPS: &[FileGroup] = &[
    FileGroup {
        label: "Office",
        icon: "word",
        types: &[
            made("Word Document", "docx", office::word_document),
            made("Excel Worksheet", "xlsx", office::excel_worksheet),
            made("PowerPoint Presentation", "pptx", office::powerpoint_presentation),
            made("OpenDocument Text", "odt", office::open_text),
            made("OpenDocument Spreadsheet", "ods", office::open_spreadsheet),
            made("OpenDocument Presentation", "odp", office::open_presentation),
            made("OpenDocument Drawing", "odg", office::open_drawing),
            text("Rich Text Document", "rtf", RICH_TEXT),
            text("CSV Table", "csv", ""),
            text("TSV Table", "tsv", ""),
            made("PDF Document", "pdf", other::pdf_document),
            text("LaTeX Document", "tex", LATEX_DOCUMENT),
        ],
    },
    FileGroup {
        label: "Picture",
        icon: "image",
        types: &[
            made("PNG Picture", "png", other::png_picture),
            made("JPEG Picture", "jpg", other::jpeg_picture),
            made("Bitmap Picture", "bmp", other::bitmap_picture),
            made("GIF Picture", "gif", other::gif_picture),
            made("WebP Picture", "webp", other::webp_picture),
            made("TIFF Picture", "tiff", other::tiff_picture),
            made("Icon", "ico", other::icon_picture),
            text("SVG Drawing", "svg", SVG_DRAWING),
        ],
    },
    FileGroup {
        label: "Archive",
        icon: "archive",
        types: &[
            made("ZIP Archive", "zip", other::zip_archive),
            made("7z Archive", "7z", other::seven_zip_archive),
            made("TAR Archive", "tar", other::tar_archive),
        ],
    },
    FileGroup {
        label: "Web and Data",
        icon: "html",
        types: &[
            text("Markdown Document", "md", ""),
            text("HTML Page", "html", HTML_PAGE),
            text("CSS Style Sheet", "css", ""),
            text("JSON File", "json", "{\n}\n"),
            text("XML File", "xml", XML_DOCUMENT),
            text("YAML File", "yaml", "---\n"),
            text("TOML File", "toml", ""),
            text("INI File", "ini", ""),
            text("Configuration File", "conf", ""),
            text("SQL Script", "sql", ""),
            text("Log File", "log", ""),
        ],
    },
    FileGroup {
        label: "Script",
        icon: "script",
        types: &[
            script("Shell Script", "sh", "#!/bin/sh\n"),
            script("Bash Script", "bash", "#!/usr/bin/env bash\nset -euo pipefail\n"),
            script("Python Script", "py", "#!/usr/bin/env python3\n"),
            script("Perl Script", "pl", "#!/usr/bin/env perl\nuse strict;\nuse warnings;\n"),
            script("Ruby Script", "rb", "#!/usr/bin/env ruby\n"),
            script("Lua Script", "lua", "#!/usr/bin/env lua\n"),
            text("PowerShell Script", "ps1", ""),
            text("Batch File", "bat", "@echo off\r\n"),
            text("Jupyter Notebook", "ipynb", JUPYTER_NOTEBOOK),
        ],
    },
    FileGroup {
        label: "Source Code",
        icon: "c",
        types: &[
            text("C Source", "c", C_PROGRAM),
            text("C++ Source", "cpp", CPP_PROGRAM),
            text("C and C++ Header", "h", "#pragma once\n"),
            text("C# Source", "cs", CSHARP_PROGRAM),
            text("Java Source", "java", JAVA_PROGRAM),
            text("Kotlin Source", "kt", "fun main() {\n}\n"),
            text("Swift Source", "swift", ""),
            text("Rust Source", "rs", "fn main() {\n}\n"),
            text("Go Source", "go", GO_PROGRAM),
            text("JavaScript File", "js", ""),
            text("TypeScript File", "ts", ""),
            text("PHP File", "php", "<?php\n"),
        ],
    },
    FileGroup {
        label: "Other",
        icon: "calendar",
        types: &[
            text("Calendar", "ics", CALENDAR),
            text("Contact", "vcf", CONTACT),
            text("Playlist", "m3u8", "#EXTM3U\n"),
            made("Sound", "wav", other::silent_sound),
            text("Patch", "patch", ""),
        ],
    },
];

pub fn all() -> impl Iterator<Item = &'static FileType> {
    GROUPS.iter().flat_map(|group| group.types)
}

impl FileType {
    pub fn file_name(&self) -> String {
        format!("New {}.{}", self.label, self.extension)
    }

    /// Creates the file. An existing one is never replaced.
    pub fn create(&self, path: &Path) -> io::Result<()> {
        const NORMAL_MODE: u32 = 0o666;
        const PROGRAM_MODE: u32 = 0o777;
        let mode = match self.content {
            Content::Script(_) => PROGRAM_MODE,
            Content::Text(_) | Content::Made(_) => NORMAL_MODE,
        };
        let mut file = OpenOptions::new().write(true).create_new(true).mode(mode).open(path)?;
        let written = match self.content {
            Content::Text(text) | Content::Script(text) => file.write_all(text.as_bytes()),
            Content::Made(make) => file.write_all(&make()),
        };
        written.inspect_err(|_| {
            // Half a file is worse than none.
            let _ = fs::remove_file(path);
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, os::unix::fs::PermissionsExt};

    use super::*;

    #[test]
    fn every_type_has_its_own_name() {
        let names: HashSet<String> = all().map(FileType::file_name).collect();
        assert_eq!(names.len(), all().count());
    }

    #[test]
    fn every_type_creates_a_file_once() {
        let kept = std::env::var_os("NTRWM_KEEP_NEW_FILES").map(std::path::PathBuf::from);
        let folder = kept
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join(format!("ntrwm-new-{}", std::process::id())));
        fs::create_dir_all(&folder).unwrap();
        for file_type in all() {
            let path = folder.join(file_type.file_name());
            file_type.create(&path).unwrap();
            let again = file_type.create(&path).unwrap_err();
            assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
            let is_program = fs::metadata(&path).unwrap().permissions().mode() & 0o100 != 0;
            assert_eq!(is_program, matches!(file_type.content, Content::Script(_)), "{}", file_type.label);
        }
        if kept.is_none() {
            fs::remove_dir_all(&folder).unwrap();
        }
    }
}
