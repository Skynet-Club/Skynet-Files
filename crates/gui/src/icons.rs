//! 文件类型分类：一个文件名属于哪一类、用什么颜色、画哪个图标。
//!
//! 这里**不画图**。图形全部来自 Lucide（见 `svg_icons`），
//! 这个模块只负责回答三个问题：
//!
//!   这是什么文件？（`kind_of`）
//!   它该是什么颜色？（`FileKind::color`）
//!   它用哪个图标？（`file_icon`）
//!
//! 判据只有扩展名——不看内容、不起进程。理由：这个图标要回答的是
//! 「这是什么文件」，扩展名就是用户自己的答案。真去嗅探内容（读魔数）
//! 会让列目录变慢，而且改错扩展名的文件反而会被认成别的东西，比不认更糟。

/// 文件的种类。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    Folder,
    Word,
    Excel,
    Ppt,
    Pdf,
    Text,
    Code,
    Archive,
    Image,
    Audio,
    Video,
    Other,
}

impl FileKind {
    /// 类型色。
    ///
    /// 和来源色（系统/个人/软件包/AI）不是一套东西，也不冲突：
    /// 来源色说「这文件从哪来」，画在名字上；类型色说「这文件是什么」，画在图标上。
    /// 两套都低饱和——深色底上一眼能分，但不能比内容还抢眼。
    pub fn color(self) -> egui::Color32 {
        use crate::theme;
        match self {
            // 文件夹和未知类型不带色：它们没有「是什么」的问题
            FileKind::Folder | FileKind::Other => theme::FAINT,
            FileKind::Word => theme::TYPE_WORD,
            FileKind::Excel => theme::TYPE_EXCEL,
            FileKind::Ppt => theme::TYPE_PPT,
            FileKind::Pdf => theme::TYPE_PDF,
            FileKind::Text => theme::TYPE_TEXT,
            FileKind::Code => theme::TYPE_CODE,
            FileKind::Archive => theme::TYPE_ARCHIVE,
            FileKind::Image => theme::TYPE_IMAGE,
            FileKind::Audio => theme::TYPE_AUDIO,
            FileKind::Video => theme::TYPE_VIDEO,
        }
    }
}

/// 这个类型用哪个 Lucide 图标。
///
/// Word / 纯文本 / PDF 共用 `file-text` 的形状——它们都是「一页纸上的字」，
/// 再用类型色分开（蓝 / 灰 / 红）。硬给它们各画一个形状，反而要编出
/// 「Word 和文本长得不一样」这种不存在的差别。
pub fn file_icon(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Folder => "folder",
        FileKind::Word | FileKind::Text | FileKind::Pdf => "file-text",
        FileKind::Excel => "file-spreadsheet",
        FileKind::Ppt => "presentation",
        FileKind::Code => "file-code",
        FileKind::Archive => "file-archive",
        FileKind::Image => "file-image",
        FileKind::Audio => "file-audio",
        FileKind::Video => "file-video",
        FileKind::Other => "file",
    }
}

/// 按扩展名判种类。大小写不敏感。
pub fn kind_of(name: &str, is_dir: bool) -> FileKind {
    if is_dir {
        return FileKind::Folder;
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "doc" | "docx" | "odt" | "rtf" | "pages" => FileKind::Word,
        "xls" | "xlsx" | "csv" | "ods" | "numbers" => FileKind::Excel,
        "ppt" | "pptx" | "odp" | "key" => FileKind::Ppt,
        "pdf" => FileKind::Pdf,
        "txt" | "md" | "markdown" | "log" | "text" | "rst" => FileKind::Text,
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "go"
        | "java" | "rb" | "sh" | "toml" | "yaml" | "yml" | "json" | "xml" | "html"
        | "css" | "sql" => FileKind::Code,
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" | "zst" => FileKind::Archive,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif"
        | "tiff" | "psd" | "avif" => FileKind::Image,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" => FileKind::Audio,
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "wmv" | "flv" => FileKind::Video,
        _ => FileKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_extension() {
        assert_eq!(kind_of("报告.docx", false), FileKind::Word);
        assert_eq!(kind_of("数据.XLSX", false), FileKind::Excel);
        assert_eq!(kind_of("演示.pptx", false), FileKind::Ppt);
        assert_eq!(kind_of("手册.pdf", false), FileKind::Pdf);
        assert_eq!(kind_of("笔记.md", false), FileKind::Text);
        assert_eq!(kind_of("说明.txt", false), FileKind::Text);
        assert_eq!(kind_of("main.rs", false), FileKind::Code);
        assert_eq!(kind_of("备份.tar.gz", false), FileKind::Archive);
        assert_eq!(kind_of("照片.png", false), FileKind::Image);
        assert_eq!(kind_of("音乐.mp3", false), FileKind::Audio);
        assert_eq!(kind_of("演示.mp4", false), FileKind::Video);
        assert_eq!(kind_of("未知.xyz", false), FileKind::Other);
        assert_eq!(kind_of("无扩展名", false), FileKind::Other);
        assert_eq!(kind_of("照片.png", true), FileKind::Folder, "目录优先于扩展名");
    }

    #[test]
    fn compound_extension() {
        assert_eq!(kind_of("archive.tar.gz", false), FileKind::Archive);
        assert_eq!(kind_of("x.tar", false), FileKind::Archive);
    }

    /// 每个类型都必须映射到一个真实存在的图标名——
    /// 拼错了的话界面会静默画空白，不测就查不出来。
    #[test]
    fn every_kind_maps_to_a_known_icon() {
        let kinds = [
            FileKind::Folder,
            FileKind::Word,
            FileKind::Excel,
            FileKind::Ppt,
            FileKind::Pdf,
            FileKind::Text,
            FileKind::Code,
            FileKind::Archive,
            FileKind::Image,
            FileKind::Audio,
            FileKind::Video,
            FileKind::Other,
        ];
        for k in kinds {
            let name = file_icon(k);
            assert!(
                crate::svg_icons::has_icon(name),
                "{k:?} 映射到 {name}，但 svg_icons 里没有这个图标"
            );
        }
    }
}
