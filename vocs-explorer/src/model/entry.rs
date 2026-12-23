//! One file or folder, and what kind of thing it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const HIDDEN: u32 = 0x2;
pub const SYSTEM: u32 = 0x4;
pub const FOLDER: u32 = 0x10;
/// The contents are in the cloud. Reading them would start a download.
pub const OFFLINE: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Folder,
    Picture,
    Video,
    Audio,
    Pdf,
    Document,
    Sheet,
    Slides,
    Text,
    Code,
    Data,
    Archive,
    Program,
    Shortcut,
    Font,
    Model,
    Other,
}

impl Kind {
    pub const ALL: [Self; 17] = [
        Self::Folder,
        Self::Picture,
        Self::Video,
        Self::Audio,
        Self::Pdf,
        Self::Document,
        Self::Sheet,
        Self::Slides,
        Self::Text,
        Self::Code,
        Self::Data,
        Self::Archive,
        Self::Program,
        Self::Shortcut,
        Self::Font,
        Self::Model,
        Self::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Picture => "Picture",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Pdf => "PDF",
            Self::Document => "Document",
            Self::Sheet => "Sheet",
            Self::Slides => "Slides",
            Self::Text => "Text",
            Self::Code => "Code",
            Self::Data => "Data",
            Self::Archive => "Archive",
            Self::Program => "Program",
            Self::Shortcut => "Shortcut",
            Self::Font => "Font",
            Self::Model => "3D model",
            Self::Other => "File",
        }
    }

    /// Goes by the ending of the name, so that a folder with 100,000 files needs no extra reads.
    pub fn of(extension: &str) -> Self {
        let mut buffer = [0u8; 12];
        let bytes = extension.as_bytes();
        let Some(lower) = buffer.get_mut(..bytes.len()) else { return Self::Other };
        lower.copy_from_slice(bytes);
        lower.make_ascii_lowercase();
        match &*lower {
            b"jpg" | b"jpeg" | b"jpe" | b"jfif" | b"png" | b"apng" | b"gif" | b"webp" | b"bmp"
            | b"dib" | b"ico" | b"cur" | b"tif" | b"tiff" | b"svg" | b"svgz" | b"heic"
            | b"heif" | b"avif" | b"jxl" | b"jxr" | b"wdp" | b"dds" | b"tga" | b"qoi" | b"ppm"
            | b"pgm" | b"pbm" | b"pnm" | b"pam" | b"exr" | b"hdr" | b"ff" | b"psd" | b"psb"
            | b"dng" | b"cr2" | b"cr3" | b"nef" | b"arw" | b"orf" | b"rw2" | b"raf" | b"pef"
            | b"srw" | b"nrw" | b"raw" => Self::Picture,
            b"mp4" | b"m4v" | b"mov" | b"mkv" | b"webm" | b"avi" | b"wmv" | b"mpg" | b"mpeg"
            | b"m2ts" | b"mts" | b"3gp" | b"3g2" | b"flv" | b"ogv" | b"asf" => Self::Video,
            b"mp3" | b"wav" | b"flac" | b"m4a" | b"aac" | b"ogg" | b"oga" | b"opus" | b"wma"
            | b"aiff" | b"aif" | b"mka" | b"mid" | b"midi" => Self::Audio,
            b"pdf" => Self::Pdf,
            b"doc" | b"docx" | b"docm" | b"dotx" | b"odt" | b"rtf" | b"epub" | b"mobi"
            | b"pages" | b"eml" | b"msg" | b"xps" | b"oxps" => Self::Document,
            b"xls" | b"xlsx" | b"xlsm" | b"xlsb" | b"ods" | b"csv" | b"tsv" | b"numbers" => {
                Self::Sheet
            }
            b"ppt" | b"pptx" | b"pptm" | b"ppsx" | b"odp" | b"key" => Self::Slides,
            b"txt" | b"md" | b"markdown" | b"mdx" | b"log" | b"rst" | b"adoc" | b"org" | b"tex"
            | b"nfo" | b"srt" | b"vtt" | b"ass" | b"sub" | b"ics" | b"vcf" | b"diff" | b"patch" => {
                Self::Text
            }
            b"json" | b"jsonl" | b"ndjson" | b"json5" | b"jsonc" | b"xml" | b"yaml" | b"yml"
            | b"toml" | b"ini" | b"cfg" | b"conf" | b"env" | b"properties" | b"reg" | b"lock"
            | b"parquet" | b"sqlite" | b"sqlite3" | b"db" | b"db3" | b"npy" | b"npz" | b"plist"
            | b"dat" | b"geojson" | b"topojson" | b"gpx" | b"kml" | b"har" | b"arrow"
            | b"feather" | b"pkl" | b"pickle" | b"onnx" | b"safetensors" | b"gguf" | b"pt"
            | b"pth" | b"h5" | b"hdf5" => Self::Data,
            b"rs" | b"py" | b"pyw" | b"pyi" | b"ipynb" | b"js" | b"mjs" | b"cjs" | b"jsx"
            | b"ts" | b"tsx" | b"cts" | b"c" | b"h" | b"cpp" | b"cc" | b"cxx" | b"hpp" | b"hh"
            | b"hxx" | b"inl" | b"cs" | b"java" | b"kt" | b"kts" | b"go" | b"rb" | b"php"
            | b"swift" | b"m" | b"mm" | b"scala" | b"lua" | b"pl" | b"pm" | b"r" | b"jl"
            | b"dart" | b"ex" | b"exs" | b"erl" | b"hs" | b"ml" | b"mli" | b"fs" | b"fsx"
            | b"clj" | b"lisp" | b"el" | b"scm" | b"vim" | b"sql" | b"sh" | b"bash" | b"zsh"
            | b"fish" | b"ps1" | b"psm1" | b"psd1" | b"bat" | b"cmd" | b"html" | b"htm"
            | b"xhtml" | b"css" | b"scss" | b"sass" | b"less" | b"vue" | b"svelte" | b"astro"
            | b"gd" | b"gdshader" | b"tscn" | b"tres" | b"glsl" | b"hlsl" | b"wgsl" | b"vert"
            | b"frag" | b"shader" | b"cmake" | b"gradle" | b"groovy" | b"zig" | b"nim" | b"v"
            | b"sv" | b"vhd" | b"asm" | b"s" | b"proto" | b"graphql" | b"gql" | b"prisma"
            | b"tf" | b"hcl" | b"nix" | b"sol" | b"vb" | b"vbs" | b"ahk" | b"pine" | b"mq4"
            | b"mq5" | b"csproj" | b"sln" | b"vcxproj" | b"xaml" | b"dockerfile" | b"mk"
            | b"gitignore" | b"editorconfig" | b"code-workspace" => Self::Code,
            b"zip" | b"7z" | b"rar" | b"tar" | b"gz" | b"tgz" | b"bz2" | b"tbz2" | b"xz"
            | b"txz" | b"zst" | b"tzst" | b"lz4" | b"lzma" | b"cab" | b"iso" | b"jar" | b"war"
            | b"apk" | b"aab" | b"whl" | b"nupkg" | b"vsix" | b"crate" | b"xpi" | b"cbz"
            | b"cbr" | b"img" | b"vhdx" => Self::Archive,
            b"exe" | b"dll" | b"msi" | b"msix" | b"appx" | b"sys" | b"scr" | b"com" | b"ocx"
            | b"cpl" | b"node" | b"pyd" => Self::Program,
            b"lnk" | b"url" | b"website" => Self::Shortcut,
            b"ttf" | b"otf" | b"ttc" | b"otc" | b"woff" | b"woff2" | b"fon" => Self::Font,
            b"stl" | b"obj" | b"3mf" | b"glb" | b"gltf" | b"ply" | b"fbx" | b"step" | b"stp"
            | b"blend" | b"dae" | b"gcode" => Self::Model,
            _ => Self::Other,
        }
    }

    /// Worth showing as a tile with a picture instead of a line of text.
    pub fn is_visual(self) -> bool {
        matches!(self, Self::Picture | Self::Video)
    }
}

/// The ending of a name without the dot. `.gitignore` counts as one, a name without a dot has none.
pub fn extension(name: &str) -> &str {
    name.rfind('.').map_or("", |dot| &name[dot + 1..])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: Arc<str>,
    pub kind: Kind,
    /// Goes somewhere else on the disk, so it is never followed while searching or measuring.
    pub link: bool,
    pub attributes: u32,
    pub size: u64,
    /// How much of it a listing says is on the disk. 0 if it did not come from a listing.
    pub disk: u64,
    /// As Windows counts it: 100 ns steps since 1601.
    pub modified: i64,
    pub created: i64,
    /// Where it is, seen from the folder that was searched. Empty for the folder itself.
    pub below: Option<Arc<str>>,
}

impl Entry {
    pub fn new(name: &str, attributes: u32) -> Self {
        let folder = attributes & FOLDER != 0;
        let kind = if folder { Kind::Folder } else { Kind::of(extension(name)) };
        Self {
            name: name.into(),
            kind,
            link: false,
            attributes,
            size: 0,
            disk: 0,
            modified: 0,
            created: 0,
            below: None,
        }
    }

    pub fn is_folder(&self) -> bool {
        self.attributes & FOLDER != 0
    }

    pub fn is_hidden(&self) -> bool {
        self.attributes & HIDDEN != 0
    }

    pub fn is_offline(&self) -> bool {
        self.attributes & OFFLINE != 0
    }

    pub fn is_database(&self) -> bool {
        ["db", "db3", "sqlite", "sqlite3"].iter().any(|x| self.extension().eq_ignore_ascii_case(x))
    }

    pub fn extension(&self) -> &str {
        if self.is_folder() { "" } else { extension(&self.name) }
    }

    pub fn path(&self, folder: &Path) -> PathBuf {
        match &self.below {
            Some(below) => folder.join(&**below).join(&*self.name),
            None => folder.join(&*self.name),
        }
    }

    /// Stays the same while the list around it changes.
    pub fn key(&self) -> (Option<Arc<str>>, Arc<str>) {
        (self.below.clone(), self.name.clone())
    }

    /// What the last column calls it.
    pub fn kind_name(&self) -> String {
        match self.kind {
            Kind::Folder if self.link => "Link".into(),
            Kind::Folder => "Folder".into(),
            Kind::Other if self.extension().is_empty() => "File".into(),
            Kind::Pdf => "PDF".into(),
            kind => {
                let extension = self.extension();
                if extension.is_empty() || extension.len() > 10 {
                    kind.name().into()
                } else {
                    extension.to_uppercase()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_go_by_the_ending_in_any_case() {
        assert_eq!(Kind::of("JPG"), Kind::Picture);
        assert_eq!(Kind::of("rs"), Kind::Code);
        assert_eq!(Kind::of(""), Kind::Other);
        assert_eq!(Kind::of("averyveryverylongending"), Kind::Other);
        assert_eq!(Entry::new("photos.jpg", FOLDER).kind, Kind::Folder);
        assert_eq!(Entry::new(".gitignore", 0).kind, Kind::Code);
        assert_eq!(extension("a.tar.gz"), "gz");
        assert_eq!(extension("Makefile"), "");
    }

    #[test]
    fn a_found_file_knows_where_it_is() {
        let mut e = Entry::new("a.txt", 0);
        assert_eq!(e.path(Path::new(r"C:\x")), Path::new(r"C:\x\a.txt"));
        e.below = Some(r"deep\er".into());
        assert_eq!(e.path(Path::new(r"C:\x")), Path::new(r"C:\x\deep\er\a.txt"));
    }
}
